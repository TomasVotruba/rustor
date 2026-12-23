//! Replaces `sprintf('%s', $value)` with `$value` when the value is a string
//! by its syntax: a string literal, an interpolated string, a `::class` fetch,
//! a parenthesized concatenation or `(string)` cast, or a local whose only
//! other mention is a top-level statement before the call assigning it a
//! string literal.

use std::collections::HashSet;

use php_parser::ast::{ExprVariable, Node};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::{funccall, nodeutil, nodewalk, variablescope};

/// Replaces `sprintf('%s', 'value')` with `'value'`.
pub struct RemoveSoleValueSprintf;

impl Rule for RemoveSoleValueSprintf {
    fn name(&self) -> &'static str {
        "remove-sole-value-sprintf"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let string_locals = collect_string_locals(root);
        let mut changed = false;
        nodewalk::replace(root, &mut |node| {
            if !unwraps(node, &string_locals) {
                return None;
            }
            let trivia = nodewalk::leading_token(node)?.free_floating;
            let Node::ExprFunctionCall(call) = node else {
                return None;
            };
            let Some(Node::Argument(argument)) = call.args.as_mut()?.get_mut(1) else {
                return None;
            };
            let mut value = argument.expr.take()?;
            changed = true;
            nodewalk::set_leading_trivia(arena, &mut value, trivia);
            Some(value)
        });
        changed
    }
}

fn argument_expr<'t, 'a>(arguments: &'t [Node<'a>], index: usize) -> Option<&'t Node<'a>> {
    match arguments.get(index)? {
        Node::Argument(argument) => argument.expr.as_ref(),
        _ => None,
    }
}

fn unwraps(node: &Node<'_>, string_locals: &HashSet<*const ExprVariable<'_>>) -> bool {
    let Some(call) = funccall::named(node, "sprintf", 2) else {
        return false;
    };
    let arguments = call.args.as_deref().unwrap_or_default();
    let Some(format @ Node::ScalarString(_)) = argument_expr(arguments, 0) else {
        return false;
    };
    let format = nodewalk::token_text(format);
    if format != "'%s'" && format != "\"%s\"" {
        return false;
    }
    let Some(value) = argument_expr(arguments, 1) else {
        return false;
    };
    let is_string_local = match value {
        Node::ExprVariable(variable) => string_locals.contains(&(&**variable as *const ExprVariable<'_>).cast()),
        _ => false,
    };
    if !is_string(value) && !is_string_local {
        return false;
    }
    // a comment inside the call goes with it
    if nodewalk::comment_text(node) != nodewalk::token_comments(nodewalk::leading_token(node)) {
        return false;
    }
    nodewalk::leading_token(value).is_some()
}

/// Whether an expression evaluates to a string by its syntax and, standing
/// where the call stood, binds as tightly as the call did.
fn is_string(node: &Node<'_>) -> bool {
    match node {
        Node::ScalarString(_) | Node::ScalarEncapsed(_) => true,
        Node::ExprBrackets(brackets) => match brackets.expr.as_ref() {
            Some(Node::ExprBinaryConcat(_) | Node::ExprCastString(_)) => true,
            Some(inner) => is_string(inner),
            None => false,
        },
        Node::ExprClassConstFetch(fetch) => {
            nodeutil::identifier_name(fetch.r#const.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("class"))
        }
        _ => false,
    }
}

/// The variable reads that provably hold a string: in a function body with no
/// goto and no hidden variable access, a local mentioned just twice - by a
/// top-level statement assigning it a string literal, then by the read after it.
fn collect_string_locals(root: &Node<'_>) -> HashSet<*const ExprVariable<'static>> {
    let mut string_locals = HashSet::new();
    nodewalk::inspect(root, &mut |node| {
        let body = match node {
            Node::StmtFunction(function) => function.stmts.as_deref(),
            Node::StmtClassMethod(method) => match method.stmt.as_ref() {
                Some(Node::StmtStmtList(list)) => list.stmts.as_deref(),
                _ => None,
            },
            Node::ExprClosure(closure) => closure.stmts.as_deref(),
            _ => None,
        };
        if let Some(body) = body
            && !body.is_empty()
        {
            add_string_locals(body, &mut string_locals);
        }
        true
    });
    string_locals
}

fn add_string_locals(body: &[Node<'_>], string_locals: &mut HashSet<*const ExprVariable<'static>>) {
    if body
        .iter()
        .any(|statement| variablescope::has_hidden_access(statement) || has_goto(statement))
    {
        return;
    }
    for statement in body {
        let Node::StmtExpression(expression) = statement else {
            continue;
        };
        let Some(position) = expression.position else {
            continue;
        };
        let Some(Node::ExprAssign(assign)) = expression.expr.as_ref() else {
            continue;
        };
        if !matches!(assign.expr, Some(Node::ScalarString(_))) {
            continue;
        }
        let Some(Node::ExprVariable(target)) = assign.var.as_ref() else {
            continue;
        };
        let Some(name) = nodeutil::identifier_name(target.name.as_ref()) else {
            continue;
        };
        let count: usize = body
            .iter()
            .map(|statement| variablescope::count_variable(statement, name))
            .sum();
        if count != 2 {
            continue;
        }
        let target: *const ExprVariable<'_> = &**target;
        for statement in body {
            nodewalk::inspect(statement, &mut |child| {
                // a nested function has variables of its own
                match child {
                    Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => {
                        return false;
                    }
                    Node::ExprVariable(variable) => {
                        let address: *const ExprVariable<'_> = &**variable;
                        if address != target
                            && nodeutil::identifier_name(variable.name.as_ref()) == Some(name)
                            && variable
                                .position
                                .is_some_and(|variable_position| variable_position.start_pos > position.end_pos)
                        {
                            string_locals.insert(address.cast());
                        }
                    }
                    _ => {}
                }
                true
            });
        }
    }
}

fn has_goto(node: &Node<'_>) -> bool {
    let mut found = false;
    nodewalk::inspect(node, &mut |child| {
        if matches!(child, Node::StmtGoto(_)) {
            found = true;
        }
        !found
    });
    found
}

#[cfg(test)]
mod tests {
    use super::RemoveSoleValueSprintf;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveSoleValueSprintf, source, expected);
    }

    #[test]
    fn unwraps_a_string_literal() {
        check("<?php\n$value = sprintf('%s', 'hi');", "<?php\n$value = 'hi';");
    }

    #[test]
    fn unwraps_an_interpolated_string_and_a_class_name() {
        check(
            "<?php\n$value = sprintf(\"%s\", \"hi $name\");\n$class = sprintf('%s', Foo::class);",
            "<?php\n$value = \"hi $name\";\n$class = Foo::class;",
        );
    }

    #[test]
    fn unwraps_a_parenthesized_concatenation() {
        check(
            "<?php\n$value = sprintf('%s', ($first . $last));",
            "<?php\n$value = ($first . $last);",
        );
    }

    #[test]
    fn keeps_a_bare_concatenation_that_would_bind_differently() {
        check(
            "<?php\n$value = $count + sprintf('%s', $first . $last);",
            "<?php\n$value = $count + sprintf('%s', $first . $last);",
        );
    }

    #[test]
    fn keeps_a_value_of_unknown_type() {
        check(
            "<?php\n$value = sprintf('%s', $welcome);",
            "<?php\n$value = sprintf('%s', $welcome);",
        );
    }

    #[test]
    fn unwraps_a_local_assigned_a_string_literal() {
        check(
            "<?php\nfunction run() {\n    $welcome = 'hello';\n    $value = sprintf('%s', $welcome);\n}",
            "<?php\nfunction run() {\n    $welcome = 'hello';\n    $value = $welcome;\n}",
        );
    }

    #[test]
    fn keeps_a_local_assigned_only_conditionally() {
        check(
            "<?php\nfunction run($flag) {\n    if ($flag) {\n        $welcome = 'hello';\n    }\n    $value = sprintf('%s', $welcome);\n}",
            "<?php\nfunction run($flag) {\n    if ($flag) {\n        $welcome = 'hello';\n    }\n    $value = sprintf('%s', $welcome);\n}",
        );
    }

    #[test]
    fn keeps_a_local_mentioned_elsewhere() {
        check(
            "<?php\nfunction run() {\n    $welcome = 'hello';\n    $this->fill($welcome);\n    $value = sprintf('%s', $welcome);\n}",
            "<?php\nfunction run() {\n    $welcome = 'hello';\n    $this->fill($welcome);\n    $value = sprintf('%s', $welcome);\n}",
        );
    }

    #[test]
    fn keeps_a_local_read_before_its_assignment() {
        check(
            "<?php\nfunction run() {\n    $value = sprintf('%s', $welcome);\n    $welcome = 'hello';\n}",
            "<?php\nfunction run() {\n    $value = sprintf('%s', $welcome);\n    $welcome = 'hello';\n}",
        );
    }

    #[test]
    fn keeps_a_same_named_variable_of_a_nested_closure() {
        check(
            "<?php\nfunction run() {\n    $welcome = 'hello';\n    return function () {\n        return sprintf('%s', $welcome);\n    };\n}",
            "<?php\nfunction run() {\n    $welcome = 'hello';\n    return function () {\n        return sprintf('%s', $welcome);\n    };\n}",
        );
    }

    #[test]
    fn keeps_a_local_assigned_a_string_outside_a_function() {
        check(
            "<?php\n$welcome = 'hello';\n$value = sprintf('%s', $welcome);",
            "<?php\n$welcome = 'hello';\n$value = sprintf('%s', $welcome);",
        );
    }

    #[test]
    fn keeps_a_number() {
        check(
            "<?php\n$value = sprintf('%s', 1000);",
            "<?php\n$value = sprintf('%s', 1000);",
        );
    }

    #[test]
    fn keeps_another_format() {
        check(
            "<?php\n$value = sprintf('%d', '5');",
            "<?php\n$value = sprintf('%d', '5');",
        );
    }
}
