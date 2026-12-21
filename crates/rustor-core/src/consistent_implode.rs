//! Puts the glue of `implode()` and `join()` first, where PHP 8 requires it:
//! `implode($items)` gains an empty glue and the legacy `implode($items, '|')`
//! becomes `implode('|', $items)`.

use php_parser::ast::{Arena, Argument, ExprFunctionCall, IntoNode, Node, ScalarString};
use php_parser::token::TokenId;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token, set_leading_trivia};
use rustor_base::rule::internal::tokens;

/// Rewrites `implode()` and `join()` calls to the glue-first argument order.
#[derive(Default)]
pub struct ConsistentImplode;

impl ConsistentImplode {
    pub fn new() -> Self {
        ConsistentImplode
    }
}

impl Rule for ConsistentImplode {
    fn name(&self) -> &'static str {
        "consistent-implode"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["implode", "join"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            for name in ["implode", "join"] {
                if funccall::named(node, name, 1).is_some() {
                    if let Node::ExprFunctionCall(call) = node {
                        changed |= prepend_empty_glue(context.arena, call);
                    }
                    break;
                }
                if funccall::named(node, name, 2).is_some() {
                    if let Node::ExprFunctionCall(call) = node {
                        changed |= swap_legacy_order(context.arena, call);
                    }
                    break;
                }
            }
            true
        });
        changed
    }
}

/// Adds the empty-string glue PHP defaults to; the new argument takes the old
/// one's leading trivia, and the old one moves behind a single space.
fn prepend_empty_glue<'a>(arena: &'a Arena, call: &mut ExprFunctionCall<'a>) -> bool {
    let Some(args) = call.args.as_mut() else {
        return false;
    };
    let Some(leading) = args.first().and_then(leading_token) else {
        return false;
    };
    let trivia = leading.free_floating;
    set_leading_trivia(arena, &mut args[0], tokens::whitespace(arena, " "));

    let string = tokens::with_trivia(
        arena,
        tokens::token(arena, TokenId::T_CONSTANT_ENCAPSED_STRING, "''"),
        trivia,
    );
    let glue = Argument {
        expr: Some(
            ScalarString {
                string_tkn: Some(string),
                value: string.value,
                ..Default::default()
            }
            .node(arena),
        ),
        ..Default::default()
    }
    .node(arena);
    args.insert(0, glue);

    let separator = tokens::char_token(arena, b',');
    match call.separator_tkns.as_mut() {
        Some(separators) => separators.insert(0, separator),
        None => {
            let mut separators = php_parser::ast::Vec::new_in(arena);
            separators.push(separator);
            call.separator_tkns = Some(separators);
        }
    }
    true
}

/// Moves a string-literal glue written second to the front, unless the first
/// argument is a string itself and the call already reads glue-first.
fn swap_legacy_order<'a>(arena: &'a Arena, call: &mut ExprFunctionCall<'a>) -> bool {
    let Some(args) = call.args.as_mut() else {
        return false;
    };
    let (Node::Argument(first), Node::Argument(second)) = (&args[0], &args[1]) else {
        return false;
    };
    if !matches!(second.expr, Some(Node::ScalarString(_))) || first.expr.as_ref().is_some_and(is_string_expression) {
        return false;
    }
    let (Some(first_leading), Some(second_leading)) = (leading_token(&args[0]), leading_token(&args[1])) else {
        return false;
    };
    let (first_trivia, second_trivia) = (first_leading.free_floating, second_leading.free_floating);
    set_leading_trivia(arena, &mut args[0], second_trivia);
    set_leading_trivia(arena, &mut args[1], first_trivia);
    args.swap(0, 1);
    true
}

fn is_string_expression(expr: &Node<'_>) -> bool {
    matches!(
        expr,
        Node::ScalarString(_)
            | Node::ScalarEncapsed(_)
            | Node::ScalarHeredoc(_)
            | Node::ScalarMagicConstant(_)
            | Node::ExprBinaryConcat(_)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn adds_the_empty_glue_to_a_one_argument_implode() {
        assert_rule(
            &ConsistentImplode,
            "<?php $joined = implode($items);",
            "<?php $joined = implode('', $items);",
        );
    }

    #[test]
    fn adds_the_empty_glue_to_a_one_argument_join() {
        assert_rule(
            &ConsistentImplode,
            "<?php $joined = join($items);",
            "<?php $joined = join('', $items);",
        );
    }

    #[test]
    fn moves_a_trailing_string_glue_to_the_front() {
        assert_rule(
            &ConsistentImplode,
            "<?php $joined = implode($items, '|');",
            "<?php $joined = implode('|', $items);",
        );
    }

    #[test]
    fn matches_the_function_name_without_regard_to_case_or_a_leading_separator() {
        assert_rule(
            &ConsistentImplode,
            "<?php $joined = \\IMPLODE($items);",
            "<?php $joined = \\IMPLODE('', $items);",
        );
    }

    #[test]
    fn keeps_a_call_already_glue_first() {
        let source = "<?php $joined = implode('|', $items);";
        assert_rule(&ConsistentImplode, source, source);
    }

    #[test]
    fn keeps_a_call_whose_first_argument_is_a_string_expression() {
        let source = "<?php implode('|' . ' ', 'should not be changed');";
        assert_rule(&ConsistentImplode, source, source);
    }

    #[test]
    fn keeps_a_call_whose_second_argument_is_not_a_string_literal() {
        let source = "<?php $joined = implode($items, $glue);";
        assert_rule(&ConsistentImplode, source, source);
    }

    #[test]
    fn keeps_a_spread_argument() {
        let source = "<?php $joined = implode(...$arguments);";
        assert_rule(&ConsistentImplode, source, source);
    }

    #[test]
    fn keeps_a_first_class_callable() {
        let source = "<?php $implode = implode(...);";
        assert_rule(&ConsistentImplode, source, source);
    }

    #[test]
    fn keeps_a_namespaced_function() {
        let source = "<?php $joined = Util\\implode($items);";
        assert_rule(&ConsistentImplode, source, source);
    }
}
