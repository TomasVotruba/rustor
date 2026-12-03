use php_parser::ast::{Argument, Node};

use crate::rule::internal::nodeutil::identifier_name;
use crate::rule::internal::nodewalk::{inspect, token_text};

/// Functions that take every argument by value, so passing an array to one
/// cannot change its type.
const BY_VALUE_FUNCTIONS: [&str; 14] = [
    "count",
    "sizeof",
    "implode",
    "in_array",
    "array_key_exists",
    "array_keys",
    "array_values",
    "array_merge",
    "is_array",
    "json_encode",
    "var_dump",
    "print_r",
    "array_map",
    "array_filter",
];

/// Counts the plain `$name = ...` assignments in a function body, or none when
/// anything else may change the variable: a reference, a compound assignment,
/// a foreach or list target, unset, a by-reference closure use, or passing it
/// to a call other than an assertion or a by-value native function. The name
/// goes without `$`.
pub fn assign_count(body: &Node<'_>, name: &str) -> Option<usize> {
    let mut count = 0;
    let mut changed = false;
    inspect(body, &mut |node| {
        if changed {
            return false;
        }
        match node {
            Node::StmtFunction(_) | Node::StmtClass(_) | Node::ExprArrowFunction(_) => return false,
            Node::ExprClosure(closure) => {
                changed = closure.uses.iter().flatten().any(|closure_use| {
                    matches!(closure_use, Node::ExprClosureUse(closure_use)
                        if closure_use.ampersand_tkn.is_some() && is_variable(closure_use.var.as_ref(), name))
                });
                return false;
            }
            Node::ExprAssign(assign) => {
                let target = assign.var.as_ref();
                if is_variable(target, name) {
                    count += 1;
                } else if !matches!(target, Some(Node::ExprVariable(_)))
                    && mentions(target, name)
                    && !matches!(target, Some(Node::ExprArrayDimFetch(_)))
                {
                    changed = true;
                }
            }
            Node::ExprAssignReference(assign) => {
                changed = is_variable(assign.var.as_ref(), name) || is_variable(assign.expr.as_ref(), name);
            }
            Node::StmtForeach(foreach) => {
                changed = mentions(foreach.key.as_ref(), name) || mentions(foreach.var.as_ref(), name);
            }
            Node::ExprArrayItem(item) => {
                changed = item.ampersand_tkn.is_some() && is_variable(item.val.as_ref(), name);
            }
            Node::StmtUnset(statement) => changed = has_direct(statement.vars.as_deref(), name),
            Node::StmtGlobal(statement) => changed = has_direct(statement.vars.as_deref(), name),
            Node::StmtStatic(statement) => {
                changed = statement.vars.iter().flatten().any(|variable| {
                    matches!(variable, Node::StmtStaticVar(variable) if is_variable(variable.var.as_ref(), name))
                });
            }
            Node::StmtCatch(catch) => changed = is_variable(catch.var.as_ref(), name),
            Node::ExprMethodCall(call) => {
                changed = passes(call.args.as_deref(), name)
                    && !looks_like_assert_call(call.var.as_ref(), call.method.as_ref());
            }
            Node::ExprStaticCall(call) => {
                changed = passes(call.args.as_deref(), name)
                    && !looks_like_assert_call(call.class.as_ref(), call.call.as_ref());
            }
            Node::ExprFunctionCall(call) => {
                changed = passes(call.args.as_deref(), name) && !is_by_value_function(call.function.as_ref());
            }
            Node::ExprNullsafeMethodCall(call) => changed = passes(call.args.as_deref(), name),
            Node::ExprNew(new) => changed = passes(new.args.as_deref(), name),
            _ => changed = is_variable(changed_variable(node), name),
        }
        true
    });
    (!changed).then_some(count)
}

/// The variable a compound assignment or an increment writes.
fn changed_variable<'t, 'a>(node: &'t Node<'a>) -> Option<&'t Node<'a>> {
    match node {
        Node::ExprAssignPlus(typed) => typed.var.as_ref(),
        Node::ExprAssignMinus(typed) => typed.var.as_ref(),
        Node::ExprAssignMul(typed) => typed.var.as_ref(),
        Node::ExprAssignDiv(typed) => typed.var.as_ref(),
        Node::ExprAssignConcat(typed) => typed.var.as_ref(),
        Node::ExprAssignMod(typed) => typed.var.as_ref(),
        Node::ExprAssignPow(typed) => typed.var.as_ref(),
        Node::ExprAssignCoalesce(typed) => typed.var.as_ref(),
        Node::ExprAssignBitwiseAnd(typed) => typed.var.as_ref(),
        Node::ExprAssignBitwiseOr(typed) => typed.var.as_ref(),
        Node::ExprAssignBitwiseXor(typed) => typed.var.as_ref(),
        Node::ExprAssignShiftLeft(typed) => typed.var.as_ref(),
        Node::ExprAssignShiftRight(typed) => typed.var.as_ref(),
        Node::ExprPreInc(typed) => typed.var.as_ref(),
        Node::ExprPreDec(typed) => typed.var.as_ref(),
        Node::ExprPostInc(typed) => typed.var.as_ref(),
        Node::ExprPostDec(typed) => typed.var.as_ref(),
        _ => None,
    }
}

/// Whether a call reads as a PHPUnit assertion, which takes its arguments by
/// value: an `assert*` method called on `$this`, `self`, `static`, or a class
/// written `Assert` or `*TestCase`. It goes by the written names alone,
/// without resolving them or the enclosing class.
fn looks_like_assert_call(receiver: Option<&Node<'_>>, method: Option<&Node<'_>>) -> bool {
    let Some(name) = identifier_name(method) else {
        return false;
    };
    if !name.to_lowercase().starts_with("assert") {
        return false;
    }
    match receiver {
        Some(variable @ Node::ExprVariable(_)) => variable_name(variable) == Some("this"),
        Some(name @ (Node::Name(_) | Node::NameFullyQualified(_))) => {
            let text = token_text(name).to_lowercase();
            text == "self"
                || text == "static"
                || text.ends_with("\\assert")
                || text == "assert"
                || text.ends_with("testcase")
        }
        _ => false,
    }
}

fn is_by_value_function(function: Option<&Node<'_>>) -> bool {
    match function {
        Some(name @ Node::Name(typed)) if typed.parts.as_ref().is_some_and(|parts| parts.len() == 1) => {
            let text = token_text(name).to_lowercase();
            BY_VALUE_FUNCTIONS.contains(&text.as_str())
        }
        _ => false,
    }
}

/// Whether the variable itself is one of the arguments.
fn passes(arguments: Option<&[Node<'_>]>, name: &str) -> bool {
    arguments
        .unwrap_or_default()
        .iter()
        .any(|argument| matches!(argument, Node::Argument(Argument { expr, .. }) if is_variable(expr.as_ref(), name)))
}

/// Whether an unset or global statement names the variable itself.
fn has_direct(variables: Option<&[Node<'_>]>, name: &str) -> bool {
    variables
        .unwrap_or_default()
        .iter()
        .any(|variable| is_variable(Some(variable), name))
}

/// Whether the variable appears anywhere under the node.
pub(super) fn mentions(node: Option<&Node<'_>>, name: &str) -> bool {
    let Some(node) = node else {
        return false;
    };
    let mut found = false;
    inspect(node, &mut |child| {
        found = found || is_variable(Some(child), name);
        !found
    });
    found
}

pub(super) fn is_variable(node: Option<&Node<'_>>, name: &str) -> bool {
    node.and_then(variable_name) == Some(name)
}

/// The name, without `$`, of a plain variable node.
pub fn variable_name<'a>(node: &Node<'a>) -> Option<&'a str> {
    let Node::ExprVariable(variable) = node else {
        return None;
    };
    let name = identifier_name(variable.name.as_ref())?;
    Some(name.strip_prefix('$').unwrap_or(name))
}

#[cfg(test)]
mod tests {
    use php_parser::ast::{IntoNode, Node, StmtStmtList};

    use super::assign_count;
    use crate::testing::with_root;

    #[test]
    fn counts_plain_assignments() {
        let cases = [
            (
                "$data = []; $data['key'] = 1; $this->assertSame(1, count($data));",
                Some(1),
            ),
            ("$data = []; $data = [1];", Some(2)),
            ("$data = []; $this->fill($data);", None),
            ("$data = []; $copy = &$data;", None),
            ("$data = []; foreach ($items as $data) {}", None),
            ("$data = []; unset($data);", None),
            ("$data = []; $data .= 'x';", None),
            ("$data = []; $callback = function () use (&$data) {};", None),
            (
                "$data = []; $callback = function () use ($data) { $data = null; };",
                Some(1),
            ),
        ];
        for (source, expected) in cases {
            let count = with_root(&format!("<?php {source}"), |arena, root| {
                let Node::Root(file) = root else { panic!("root") };
                let body = StmtStmtList {
                    stmts: file.stmts.take(),
                    ..Default::default()
                }
                .node(arena);
                assign_count(&body, "data")
            });
            assert_eq!(count, expected, "{source}");
        }
    }
}
