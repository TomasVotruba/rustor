//! Adds arguments to a call and reads how they are passed.

use php_parser::ast::{Arena, Argument, IntoNode, Node, Vec};
use php_parser::token::Token;

use super::snippet::space;
use crate::rule::internal::nodewalk::set_leading_trivia;
use crate::rule::internal::tokens;

/// Adds a positional argument after the last one, `, expr`. A list ending with a trailing comma is left alone.
pub fn append_argument<'a>(
    arena: &'a Arena,
    arguments: &mut Option<Vec<'a, Node<'a>>>,
    separators: &mut Option<Vec<'a, &'a Token<'a>>>,
    mut expr: Node<'a>,
) -> bool {
    let argument_count = arguments.as_ref().map_or(0, |list| list.len());
    let separator_count = separators.as_ref().map_or(0, |list| list.len());
    if argument_count == 0 || separator_count >= argument_count {
        return false;
    }
    set_leading_trivia(arena, &mut expr, space(arena));
    separators
        .get_or_insert_with(|| Vec::new_in(arena))
        .push(tokens::char_token(arena, b','));
    arguments.get_or_insert_with(|| Vec::new_in(arena)).push(
        Argument {
            expr: Some(expr),
            ..Default::default()
        }
        .node(arena),
    );
    true
}

/// Whether every argument is passed positionally, with no name and no spread.
pub fn plain_arguments(arguments: &[Node<'_>]) -> bool {
    arguments.iter().all(|argument| {
        matches!(argument, Node::Argument(argument)
            if argument.name.is_none()
                && argument.variadic_tkn.is_none()
                && argument.placeholder_tkn.is_none()
                && argument.expr.is_some())
    })
}
