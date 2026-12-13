//! Turns an `array_push()` statement with a single value into
//! `$items[] = $value;`. A call that pushes 2 or more values is kept, as it
//! would turn into several statements.

use php_parser::ast::{Arena, ExprArrayDimFetch, ExprAssign, IntoNode, Node, StmtExpression, Vec};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nodewalk::{
    comment_text, leading_token, rewrite_statements, set_leading_trivia, token_comments,
};
use rustor_base::rule::internal::sideeffect;
use rustor_base::rule::internal::tokens;

/// Replaces `array_push($items, $item);` with `$items[] = $item;`.
#[derive(Default)]
pub struct ChangeArrayPushToArrayAssign;

impl ChangeArrayPushToArrayAssign {
    pub fn new() -> Self {
        ChangeArrayPushToArrayAssign
    }
}

impl Rule for ChangeArrayPushToArrayAssign {
    fn name(&self) -> &'static str {
        "change-array-push-to-array-assign"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        rewrite_statements(root, &mut |statements| {
            if !statements.iter().any(is_convertible) {
                return;
            }
            changed = true;
            let all = std::mem::replace(statements, Vec::new_in(arena));
            for statement in all {
                if is_convertible(&statement) {
                    statements.push(to_assignment(arena, statement));
                } else {
                    statements.push(statement);
                }
            }
        });
        changed
    }
}

/// The `array_push()` call a statement holds, with exactly one value.
fn push_call<'t, 'a>(statement: &'t Node<'a>) -> Option<&'t [Node<'a>]> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let call = expression.expr.as_ref()?;
    let Node::ExprFunctionCall(function_call) = call else {
        return None;
    };
    let count = function_call.args.as_ref().map_or(0, |args| args.len());
    if count != 2 {
        return None;
    }
    funccall::named(call, "array_push", count)?.args.as_deref()
}

fn argument_expr<'t, 'a>(argument: &'t Node<'a>) -> Option<&'t Node<'a>> {
    match argument {
        Node::Argument(argument) => argument.expr.as_ref(),
        _ => None,
    }
}

fn is_convertible(statement: &Node<'_>) -> bool {
    let Some(arguments) = push_call(statement) else {
        return false;
    };
    let Some(target) = argument_expr(&arguments[0]) else {
        return false;
    };
    if !is_writable(target) {
        return false;
    }
    // only the comments leading the statement survive
    comment_text(statement) == token_comments(leading_token(statement))
}

fn to_assignment<'a>(arena: &'a Arena, mut statement: Node<'a>) -> Node<'a> {
    let statement_leading = leading_token(&statement).and_then(|token| token.free_floating);
    let Node::StmtExpression(expression) = &mut statement else {
        return statement;
    };
    let Some(Node::ExprFunctionCall(call)) = expression.expr.as_mut() else {
        return statement;
    };
    let mut arguments = funccall::take_argument_expressions(call).into_iter();
    let (Some(mut target), Some(mut value)) = (arguments.next(), arguments.next()) else {
        return statement;
    };
    set_leading_trivia(arena, &mut target, statement_leading);
    set_leading_trivia(arena, &mut value, tokens::whitespace(arena, " "));

    let equal = tokens::with_trivia(arena, tokens::char_token(arena, b'='), tokens::whitespace(arena, " "));
    StmtExpression {
        expr: Some(
            ExprAssign {
                var: Some(
                    ExprArrayDimFetch {
                        var: Some(target),
                        open_bracket_tkn: Some(tokens::char_token(arena, b'[')),
                        close_bracket_tkn: Some(tokens::char_token(arena, b']')),
                        ..Default::default()
                    }
                    .node(arena),
                ),
                equal_tkn: Some(equal),
                expr: Some(value),
                ..Default::default()
            }
            .node(arena),
        ),
        semi_colon_tkn: Some(tokens::char_token(arena, b';')),
        ..Default::default()
    }
    .node(arena)
}

fn is_writable(target: &Node<'_>) -> bool {
    matches!(
        target,
        Node::ExprVariable(_)
            | Node::ExprPropertyFetch(_)
            | Node::ExprArrayDimFetch(_)
            | Node::ExprStaticPropertyFetch(_)
    ) && sideeffect::pure(Some(target))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn pushes_a_single_value() {
        assert_rule(
            &ChangeArrayPushToArrayAssign,
            "<?php\nfunction run($item)\n{\n    $items = [];\n    array_push($items, $item);\n    return $items;\n}",
            "<?php\nfunction run($item)\n{\n    $items = [];\n    $items[] = $item;\n    return $items;\n}",
        );
    }

    #[test]
    fn pushes_a_single_value_keeping_the_comment() {
        assert_rule(
            &ChangeArrayPushToArrayAssign,
            "<?php\nfunction run()\n{\n    // collect\n    \\array_push($this->items, $first);\n}",
            "<?php\nfunction run()\n{\n    // collect\n    $this->items[] = $first;\n}",
        );
    }

    #[test]
    fn pushes_any_single_value_even_a_call() {
        assert_rule(
            &ChangeArrayPushToArrayAssign,
            "<?php\narray_push($items, $this->load());",
            "<?php\n$items[] = $this->load();",
        );
    }

    #[test]
    fn keeps_several_values() {
        let source = "<?php\narray_push($items, $item, $item2, $item3);";
        assert_rule(&ChangeArrayPushToArrayAssign, source, source);
    }

    #[test]
    fn keeps_a_target_built_by_a_call() {
        let source = "<?php\narray_push($this->getItems()->all, $item);";
        assert_rule(&ChangeArrayPushToArrayAssign, source, source);
    }

    #[test]
    fn keeps_a_used_return_value() {
        let source = "<?php\n$count = array_push($items, $item);";
        assert_rule(&ChangeArrayPushToArrayAssign, source, source);
    }

    #[test]
    fn keeps_a_spread_value() {
        let source = "<?php\narray_push($items, ...$others);";
        assert_rule(&ChangeArrayPushToArrayAssign, source, source);
    }

    #[test]
    fn keeps_a_call_with_no_value() {
        let source = "<?php\narray_push($items);";
        assert_rule(&ChangeArrayPushToArrayAssign, source, source);
    }
}
