//! Appends to comma separated lists.

use php_parser::ast::{Arena, Node, Vec};
use php_parser::token::Token;

use super::snippet::{set_leading, space};
use crate::rule::internal::tokens;

/// Appends item to a comma separated list - arguments or parameters - after a `, `; a trailing comma stays
/// trailing.
pub fn append_to_list<'a>(
    arena: &'a Arena,
    items: &mut Option<Vec<'a, Node<'a>>>,
    separators: &mut Option<Vec<'a, &'a Token<'a>>>,
    mut item: Node<'a>,
) {
    let list = items.get_or_insert_with(|| Vec::new_in(arena));
    if list.is_empty() {
        set_leading(arena, &mut item, None);
        list.push(item);
        return;
    }
    set_leading(arena, &mut item, space(arena));
    list.push(item);
    separators
        .get_or_insert_with(|| Vec::new_in(arena))
        .push(tokens::char_token(arena, b','));
}
