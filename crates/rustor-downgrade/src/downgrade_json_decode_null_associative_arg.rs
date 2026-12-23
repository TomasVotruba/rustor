//! Rewrites a null associative argument of `json_decode()`, which PHP 7.2 made
//! mean "use the flags": a literal null becomes true, anything that may be null
//! becomes `$x === null ?: $x`.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Node, Vec};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::boolexpr::is_bool;
use rustor_base::rule::internal::downgrade::{bool_properties, node_id, replace_expression, replace_with_parent};
use rustor_base::rule::internal::flow::{Type, TypeMap};
use rustor_base::rule::internal::funccall::{is_constant, single_name_part};
use rustor_base::rule::internal::nativetype::{Kind, Resolver};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::inspect;
use rustor_base::rule::internal::propertyinit::{this_property_name, variable_name};
use rustor_base::rule::internal::sideeffect;
use rustor_base::rule::internal::snippet::print;

/// Downgrades the associative argument of `json_decode()`.
#[derive(Default)]
pub struct DowngradeJsonDecodeNullAssociativeArg;

impl Rule for DowngradeJsonDecodeNullAssociativeArg {
    fn name(&self) -> &'static str {
        "downgrade-json-decode-null-associative-arg"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["json_decode"]
    }

    /// An argument proven bool or not null is left alone, and one that could
    /// do something when evaluated too, as the ternary reads it twice.
    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let replacements = replacements(root, context);
        if replacements.is_empty() {
            return false;
        }
        let mut changed = false;
        replace_with_parent(root, &mut |node, parent| {
            let code = replacements.get(&node_id(node))?;
            let replaced = replace_expression(context.arena, code, node, parent);
            changed |= replaced.is_some();
            replaced
        });
        changed
    }
}

/// The code each associative argument to rewrite becomes, by node id.
fn replacements<'a>(root: &Node<'a>, context: &FileContext<'a>) -> HashMap<usize, String> {
    let mut found = HashMap::new();
    let mut resolver = None;
    let mut types = None;
    let not_null = not_null_arguments(root);
    inspect(root, &mut |node| {
        let Node::ExprFunctionCall(call) = node else {
            return true;
        };
        let arguments = call.args.as_deref().unwrap_or_default();
        if arguments.len() < 2 {
            return true;
        }
        if !single_name_part(call.function.as_ref())
            .is_some_and(|part| text(part.value).eq_ignore_ascii_case("json_decode"))
        {
            return true;
        }
        for argument in arguments {
            let Node::Argument(argument) = argument else {
                return true;
            };
            if argument.name.is_some() || argument.variadic_tkn.is_some() {
                return true;
            }
        }
        let Node::Argument(argument) = &arguments[1] else {
            return true;
        };
        let Some(expr) = argument.expr.as_ref() else {
            return true;
        };
        if let Node::ExprTernary(ternary) = expr
            && ternary.if_true.is_none()
        {
            return true;
        }
        if is_constant(expr, "null") {
            found.insert(node_id(expr), "true".to_string());
            return true;
        }
        let resolver = resolver.get_or_insert_with(|| Resolver::cached(root, context));
        let types = types.get_or_insert_with(|| context.file_types_alone(root));
        if not_null.contains(&node_id(expr))
            || resolver.kind(expr) == Kind::Bool
            || is_documented_bool(types, expr)
            || !sideeffect::free(expr)
        {
            return true;
        }
        let printed = print(expr);
        found.insert(node_id(expr), format!("{printed} === null ?: {printed}"));
        true
    });
    found
}

/// Whether the expression is a property fetch whose type, by its `@var` too, is a bool, as Rector reads it.
fn is_documented_bool(types: &TypeMap, expr: &Node<'_>) -> bool {
    matches!(expr, Node::ExprPropertyFetch(_) | Node::ExprStaticPropertyFetch(_))
        && types.documented(expr).is_some_and(Type::is_bool)
}

/// The expressions known to be bool or not null, by node id: a `$this->name`
/// fetch of a property only a bool constructor parameter fills, and a variable
/// read in the statement right after `if ($name === null) { $name = <bool>; }`.
fn not_null_arguments(root: &Node<'_>) -> HashSet<usize> {
    let mut marked = HashSet::new();
    inspect(root, &mut |node| {
        if !matches!(node, Node::StmtClass(_)) {
            return true;
        }
        let properties = bool_properties(node);
        if properties.is_empty() {
            return true;
        }
        inspect(node, &mut |child| {
            if this_property_name(Some(child)).is_some_and(|name| properties.contains(name)) {
                marked.insert(node_id(child));
            }
            true
        });
        true
    });
    inspect(root, &mut |node| {
        let Some(Some(statements)) = statement_list(node) else {
            return true;
        };
        for index in 1..statements.len() {
            let Some(name) = null_defaulted(&statements[index - 1]) else {
                continue;
            };
            inspect(&statements[index], &mut |child| {
                if variable_name(Some(child)) == Some(name) {
                    marked.insert(node_id(child));
                }
                true
            });
        }
        true
    });
    marked
}

/// The statement list a node holds, as the statement rewrite walks them.
fn statement_list<'t, 'a>(node: &'t Node<'a>) -> Option<&'t Option<Vec<'a, Node<'a>>>> {
    Some(match node {
        Node::Root(n) => &n.stmts,
        Node::StmtCase(n) => &n.stmts,
        Node::StmtCatch(n) => &n.stmts,
        Node::StmtClass(n) => &n.stmts,
        Node::StmtDefault(n) => &n.stmts,
        Node::StmtFinally(n) => &n.stmts,
        Node::StmtFunction(n) => &n.stmts,
        Node::StmtEnum(n) => &n.stmts,
        Node::StmtInterface(n) => &n.stmts,
        Node::StmtNamespace(n) => &n.stmts,
        Node::StmtStmtList(n) => &n.stmts,
        Node::StmtTrait(n) => &n.stmts,
        Node::StmtTry(n) => &n.stmts,
        Node::ExprClosure(n) => &n.stmts,
        _ => return None,
    })
}

/// The variable an `if ($name === null) { $name = <bool>; }` statement fills
/// with a bool when it is null.
fn null_defaulted<'a>(statement: &Node<'a>) -> Option<&'a str> {
    let Node::StmtIf(if_node) = statement else {
        return None;
    };
    if if_node.else_if.as_ref().is_some_and(|else_if| !else_if.is_empty()) || if_node.r#else.is_some() {
        return None;
    }
    let Some(Node::ExprBinaryIdentical(identical)) = if_node.cond.as_ref() else {
        return None;
    };
    if !identical.right.as_ref().is_some_and(|right| is_constant(right, "null")) {
        return None;
    }
    let name = variable_name(identical.left.as_ref())?;
    let Some(Node::StmtStmtList(body)) = if_node.stmt.as_ref() else {
        return None;
    };
    let [Node::StmtExpression(expression)] = body.stmts.as_deref().unwrap_or_default() else {
        return None;
    };
    let Some(Node::ExprAssign(assign)) = expression.expr.as_ref() else {
        return None;
    };
    if variable_name(assign.var.as_ref()) != Some(name) || !assign.expr.as_ref().is_some_and(is_bool) {
        return None;
    }
    Some(name)
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeJsonDecodeNullAssociativeArg;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(
            &DowngradeJsonDecodeNullAssociativeArg,
            Version::new(8, 4),
            source,
            expected,
        );
    }

    #[test]
    fn turns_a_null_literal_into_true() {
        check(
            "<?php $value = json_decode('{}', null);",
            "<?php $value = json_decode('{}', true);",
        );
    }

    #[test]
    fn wraps_a_possibly_null_variable() {
        check(
            "<?php function run(string $json, ?bool $associative) { return json_decode($json, $associative); }",
            "<?php function run(string $json, ?bool $associative) { return json_decode($json, $associative === null ?: $associative); }",
        );
    }

    #[test]
    fn wraps_a_property_fetch() {
        check(
            "<?php $data = \\json_decode($data, $this->assoc, $this->depth);",
            "<?php $data = \\json_decode($data, $this->assoc === null ?: $this->assoc, $this->depth);",
        );
    }

    #[test]
    fn leaves_a_bool_parameter_alone() {
        let source = "<?php function run(bool $associative) { return json_decode('{}', $associative); }";
        check(source, source);
    }

    #[test]
    fn leaves_a_bool_cast_alone() {
        let source = "<?php $value = json_decode($json, (bool) $associative);";
        check(source, source);
    }

    #[test]
    fn leaves_an_already_downgraded_argument_alone() {
        let source = "<?php $value = json_decode($json, $associative === null ?: $associative);";
        check(source, source);
    }

    #[test]
    fn leaves_a_variable_defaulted_right_before_alone() {
        let source = "<?php function run(string $json, ?bool $associative) {
    if ($associative === null) {
        $associative = true;
    }
    return json_decode($json, $associative);
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_property_filled_from_a_bool_constructor_parameter_alone() {
        let source = "<?php final class Decoder {
    private $assoc;
    /** @param bool $assoc */
    public function __construct($assoc = false) { $this->assoc = $assoc; }
    public function run($data) { return \\json_decode($data, $this->assoc); }
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_call_argument_alone_it_would_run_twice() {
        let source = "<?php $value = json_decode($json, $options->assoc());";
        check(source, source);
    }

    #[test]
    fn leaves_a_property_documented_as_a_bool_alone() {
        let source = "<?php\nclass SomeClass\n{\n    /** @var bool */\n    private $assoc = true;\n\n    public function run($json)\n    {\n        return json_decode($json, $this->assoc);\n    }\n}";
        check(source, source);
    }
}
