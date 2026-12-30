//! Builds casts.

use php_parser::ast::{Arena, ExprCastInt, IntoNode, Node};
use php_parser::token::TokenId;

use super::nodewalk::{leading_token, set_leading_trivia};
use super::{precedence, tokens};

/// Builds `(int) expr`, the cast taking over the leading trivia.
pub fn cast_int<'a>(arena: &'a Arena, mut expr: Node<'a>) -> Node<'a> {
    let mut cast_token = tokens::token(arena, TokenId::T_INT_CAST, "(int)");
    if let Some(leading) = leading_token(&expr) {
        cast_token = tokens::with_trivia(arena, cast_token, leading.free_floating);
        set_leading_trivia(arena, &mut expr, tokens::whitespace(arena, " "));
    }
    let mut cast = ExprCastInt {
        cast_tkn: Some(cast_token),
        ..Default::default()
    }
    .node(arena);
    if precedence::level(&expr) < precedence::level(&cast) {
        expr = precedence::wrap(arena, expr);
    }
    if let Node::ExprCastInt(typed) = &mut cast {
        typed.expr = Some(expr);
    }
    cast
}
