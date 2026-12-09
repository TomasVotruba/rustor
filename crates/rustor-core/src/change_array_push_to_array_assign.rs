//! Turns an `array_push()` statement into one `$items[] = $value;` assignment
//! per pushed value. The array argument is repeated in every assignment, so it
//! has to be a plain variable, property or subscript. With several values,
//! each assignment runs before the next value is evaluated, so the values have
//! to be side-effect-free and must not read the array they are pushed onto.

use std::collections::HashSet;

use php_parser::ast::{Arena, ExprArrayDimFetch, ExprAssign, IntoNode, Node, StmtExpression, Vec};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nodewalk::{
    clone, comment_text, indentation, inspect, leading_token, rewrite_statements, set_leading_trivia, token_comments,
    token_text,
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
                    statements.extend(to_assignments(arena, statement));
                } else {
                    statements.push(statement);
                }
            }
        });
        changed
    }
}

/// The `array_push()` call a statement holds, with at least one value.
fn push_call<'t, 'a>(statement: &'t Node<'a>) -> Option<&'t [Node<'a>]> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let call = expression.expr.as_ref()?;
    let Node::ExprFunctionCall(function_call) = call else {
        return None;
    };
    let count = function_call.args.as_ref().map_or(0, |args| args.len());
    if count < 2 {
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
    let values: std::vec::Vec<&Node<'_>> = arguments[1..].iter().filter_map(argument_expr).collect();
    if values.len() > 1 && !independent_of(&values, target) {
        return false;
    }
    // only the comments leading the statement survive
    comment_text(statement) == token_comments(leading_token(statement))
}

fn to_assignments<'a>(arena: &'a Arena, mut statement: Node<'a>) -> std::vec::Vec<Node<'a>> {
    let statement_leading = leading_token(&statement).and_then(|token| token.free_floating);
    let indent = indentation(&statement);
    let Node::StmtExpression(expression) = &mut statement else {
        return vec![statement];
    };
    let Some(Node::ExprFunctionCall(call)) = expression.expr.as_mut() else {
        return vec![statement];
    };
    let mut arguments = funccall::take_argument_expressions(call).into_iter();
    let Some(target) = arguments.next() else {
        return std::vec::Vec::new();
    };

    let mut assignments = std::vec::Vec::new();
    for (index, mut value) in arguments.enumerate() {
        let mut array_target = clone(arena, &target);
        let leading = if index == 0 {
            statement_leading
        } else {
            tokens::whitespace(arena, &format!("\n{indent}"))
        };
        set_leading_trivia(arena, &mut array_target, leading);
        set_leading_trivia(arena, &mut value, tokens::whitespace(arena, " "));

        let equal = tokens::with_trivia(arena, tokens::char_token(arena, b'='), tokens::whitespace(arena, " "));
        assignments.push(
            StmtExpression {
                expr: Some(
                    ExprAssign {
                        var: Some(
                            ExprArrayDimFetch {
                                var: Some(array_target),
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
            .node(arena),
        );
    }
    assignments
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

/// Whether every value is side-effect-free and reads no variable the target
/// is built from, so pushing one cannot change the next.
fn independent_of(values: &[&Node<'_>], target: &Node<'_>) -> bool {
    let target_text = token_text(target);
    let target_variables = variable_names(target);
    values.iter().all(|value| {
        sideeffect::pure(Some(value))
            && !token_text(value).contains(&target_text)
            && variable_names(value).is_disjoint(&target_variables)
    })
}

fn variable_names(node: &Node<'_>) -> HashSet<String> {
    let mut names = HashSet::new();
    inspect(node, &mut |child| {
        if let Node::ExprVariable(_) = child {
            names.insert(token_text(child));
        }
        true
    });
    names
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
    fn pushes_several_values_one_per_line_keeping_the_comment() {
        assert_rule(
            &ChangeArrayPushToArrayAssign,
            "<?php\nfunction run()\n{\n    // collect\n    \\array_push($this->items, $first, 'second', self::THIRD);\n}",
            "<?php\nfunction run()\n{\n    // collect\n    $this->items[] = $first;\n    $this->items[] = 'second';\n    $this->items[] = self::THIRD;\n}",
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
    fn keeps_several_values_when_one_is_a_call() {
        let source = "<?php\narray_push($items, $first, $this->load());";
        assert_rule(&ChangeArrayPushToArrayAssign, source, source);
    }

    #[test]
    fn keeps_several_values_when_one_reads_the_array() {
        let source = "<?php\narray_push($items, $first, $items[0]);";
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
