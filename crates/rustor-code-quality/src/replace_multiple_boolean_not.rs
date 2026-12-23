//! Collapses a chain of `!` operators: an even count turns into a `(bool)`
//! cast, an odd count into a single `!`.

use php_parser::ast::{Arena, ExprBrackets, ExprCastBool, IntoNode, Node};
use php_parser::token::TokenId;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk;
use rustor_base::rule::internal::tokens;

/// Replaces `!!$value` with `(bool) $value`.
pub struct ReplaceMultipleBooleanNot;

impl Rule for ReplaceMultipleBooleanNot {
    fn name(&self) -> &'static str {
        "replace-multiple-boolean-not"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        nodewalk::replace(root, &mut |node| collapse(context.arena, node, &mut changed));
        changed
    }
}

fn collapse<'a>(arena: &'a Arena, node: &mut Node<'a>, changed: &mut bool) -> Option<Node<'a>> {
    if !matches!(node, Node::ExprBooleanNot(_)) {
        return None;
    }
    let Node::ExprBooleanNot(outer) = &*node else {
        return None;
    };
    let mut depth = 0;
    let mut operand = outer.expr.as_ref()?;
    while let Node::ExprBooleanNot(inner) = operand {
        depth += 1;
        operand = inner.expr.as_ref()?;
    }
    if depth == 0 {
        return None;
    }
    // a comment past the first operator would be dropped with the others
    if nodewalk::comment_text(node) != nodewalk::token_comments(outer.exclamation_tkn) {
        return None;
    }
    *changed = true;

    let Node::ExprBooleanNot(outer) = node else {
        return None;
    };
    let mut operand = outer.expr.take()?;
    while let Node::ExprBooleanNot(inner) = operand {
        operand = inner.expr.take()?;
    }

    if depth % 2 == 0 {
        nodewalk::set_leading_trivia(arena, &mut operand, None);
        outer.expr = Some(operand);
        return None;
    }

    let cast_trivia = outer.exclamation_tkn.and_then(|token| token.free_floating);
    let cast_token = tokens::with_trivia(arena, tokens::token(arena, TokenId::T_BOOL_CAST, "(bool)"), cast_trivia);
    let space = tokens::whitespace(arena, " ");
    // `!` binds looser than `instanceof` and an assignment, a cast does not
    if binds_tighter_than_cast(&operand) {
        nodewalk::set_leading_trivia(arena, &mut operand, space);
    } else {
        nodewalk::set_leading_trivia(arena, &mut operand, None);
        operand = ExprBrackets {
            open_parenthesis_tkn: Some(tokens::with_trivia(arena, tokens::char_token(arena, b'('), space)),
            expr: Some(operand),
            close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
            ..Default::default()
        }
        .node(arena);
    }
    Some(
        ExprCastBool {
            cast_tkn: Some(cast_token),
            expr: Some(operand),
            ..Default::default()
        }
        .node(arena),
    )
}

fn binds_tighter_than_cast(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::ExprVariable(_)
            | Node::ExprPropertyFetch(_)
            | Node::ExprNullsafePropertyFetch(_)
            | Node::ExprStaticPropertyFetch(_)
            | Node::ExprArrayDimFetch(_)
            | Node::ExprConstFetch(_)
            | Node::ExprClassConstFetch(_)
            | Node::ExprFunctionCall(_)
            | Node::ExprMethodCall(_)
            | Node::ExprNullsafeMethodCall(_)
            | Node::ExprStaticCall(_)
            | Node::ExprIsset(_)
            | Node::ExprEmpty(_)
            | Node::ExprBrackets(_)
            | Node::ScalarString(_)
            | Node::ScalarLnumber(_)
            | Node::ScalarDnumber(_)
            | Node::ScalarEncapsed(_)
            | Node::ExprArray(_)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn casts_a_double_negation_to_bool() {
        assert_rule(
            &ReplaceMultipleBooleanNot,
            "<?php\n$bool = !!$value;",
            "<?php\n$bool = (bool) $value;",
        );
    }

    #[test]
    fn keeps_a_single_negation_of_a_triple_one() {
        assert_rule(
            &ReplaceMultipleBooleanNot,
            "<?php\n$bool = !!!$value;",
            "<?php\n$bool = !$value;",
        );
    }

    #[test]
    fn casts_a_quadruple_negation_to_bool() {
        assert_rule(
            &ReplaceMultipleBooleanNot,
            "<?php\nreturn !! !! $this->isValid();",
            "<?php\nreturn (bool) $this->isValid();",
        );
    }

    #[test]
    fn wraps_an_instanceof_the_cast_would_otherwise_bind_tighter_than() {
        assert_rule(
            &ReplaceMultipleBooleanNot,
            "<?php\n$bool = !!$value instanceof Foo;",
            "<?php\n$bool = (bool) ($value instanceof Foo);",
        );
    }

    #[test]
    fn keeps_a_single_negation() {
        assert_rule(
            &ReplaceMultipleBooleanNot,
            "<?php\n$bool = !$value;",
            "<?php\n$bool = !$value;",
        );
    }

    #[test]
    fn keeps_a_negation_chain_with_a_comment_inside() {
        assert_rule(
            &ReplaceMultipleBooleanNot,
            "<?php\n$bool = ! /* twice */ !$value;",
            "<?php\n$bool = ! /* twice */ !$value;",
        );
    }
}
