//! Matching shared by the rules that fold a hand written three-way comparison
//! into the `<=>` operator PHP 7.0 added.

use php_parser::ast::{Arena, ExprBinarySpaceship, IntoNode, Node};
use php_parser::token::TokenId;

use super::nodeutil::text;
use super::nodewalk::{set_leading_trivia, token_text};
use super::{sideeffect, tokens};

/// The expression inside any parentheses around it.
pub fn unwrap<'t, 'a>(mut expr: &'t Node<'a>) -> &'t Node<'a> {
    while let Node::ExprBrackets(brackets) = expr {
        let Some(inner) = brackets.expr.as_ref() else {
            return expr;
        };
        expr = inner;
    }
    expr
}

/// Like [`unwrap`], taking the expression out of its parentheses.
pub fn unwrap_owned<'a>(mut expr: Node<'a>) -> Node<'a> {
    loop {
        let Node::ExprBrackets(brackets) = expr else {
            return expr;
        };
        let Some(inner) = brackets.expr.take() else {
            return Node::ExprBrackets(brackets);
        };
        expr = inner;
    }
}

/// An integer literal among -1, 0 and 1, parentheses allowed.
pub fn int_value(expr: &Node<'_>) -> Option<i32> {
    match unwrap(expr) {
        Node::ExprUnaryMinus(minus) => match minus.expr.as_ref().and_then(int_value) {
            Some(1) => Some(-1),
            _ => None,
        },
        Node::ScalarLnumber(number) => match text(number.value) {
            "0" => Some(0),
            "1" => Some(1),
            _ => None,
        },
        _ => None,
    }
}

/// The operands of a `<` or `>` comparison, parentheses allowed, with whether
/// it is `<`.
pub fn comparison<'t, 'a>(expr: &'t Node<'a>) -> Option<(&'t Node<'a>, &'t Node<'a>, bool)> {
    match unwrap(expr) {
        Node::ExprBinarySmaller(comparison) => Some((comparison.left.as_ref()?, comparison.right.as_ref()?, true)),
        Node::ExprBinaryGreater(comparison) => Some((comparison.left.as_ref()?, comparison.right.as_ref()?, false)),
        _ => None,
    }
}

/// Whether two operands are written the same way and can be evaluated once
/// instead of twice.
pub fn same(first: &Node<'_>, second: &Node<'_>) -> bool {
    token_text(first) == token_text(second) && sideeffect::pure(Some(first))
}

/// Builds `left <=> right`, each operand on a single leading space so the
/// result reads well after `return` or `=`.
pub fn new<'a>(arena: &'a Arena, left: Node<'a>, right: Node<'a>) -> Node<'a> {
    let mut left = unwrap_owned(left);
    let mut right = unwrap_owned(right);
    for operand in [&mut left, &mut right] {
        set_leading_trivia(arena, operand, tokens::whitespace(arena, " "));
    }
    let operator = tokens::token(arena, TokenId::T_SPACESHIP, "<=>");
    ExprBinarySpaceship {
        left: Some(left),
        op_tkn: Some(tokens::with_trivia(arena, operator, tokens::whitespace(arena, " "))),
        right: Some(right),
        ..Default::default()
    }
    .node(arena)
}
