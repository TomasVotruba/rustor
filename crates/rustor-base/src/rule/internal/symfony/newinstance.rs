//! Builds a `new` expression from a static call.

use php_parser::ast::{Arena, ExprNew, ExprStaticCall, IntoNode, Node};
use php_parser::token::TokenId;

use super::snippet::space;
use crate::rule::internal::nodewalk::{leading_token, set_leading_trivia};
use crate::rule::internal::tokens;

/// Builds `new Class(arguments)` standing in for a static call, taking over the call's arguments and its leading
/// trivia.
pub fn new_from_static_call<'a>(arena: &'a Arena, call: &mut ExprStaticCall<'a>, mut class: Node<'a>) -> Node<'a> {
    // the class may be the call's own, already taken out of it
    let leading = call
        .class
        .as_ref()
        .and_then(leading_token)
        .or_else(|| leading_token(&class))
        .and_then(|leading| leading.free_floating);
    set_leading_trivia(arena, &mut class, space(arena));
    let new_token = tokens::with_trivia(arena, tokens::token(arena, TokenId::T_NEW, "new"), leading);
    ExprNew {
        new_tkn: Some(new_token),
        class: Some(class),
        open_parenthesis_tkn: call.open_parenthesis_tkn,
        args: call.args.take(),
        separator_tkns: call.separator_tkns.take(),
        close_parenthesis_tkn: call.close_parenthesis_tkn,
        ..Default::default()
    }
    .node(arena)
}
