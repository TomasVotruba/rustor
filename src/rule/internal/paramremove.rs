//! Drops items from a comma-separated list, keeping the separators and
//! whitespace of what stays in place.

use php_parser::ast::{Arena, Node, Vec};
use php_parser::token::Token;

use super::nodewalk::{leading_token, set_leading_trivia};
use super::tokens::{self, whitespace_only};

/// Drops the items at the given indexes. A dropped first item hands its
/// leading whitespace to the item that takes its place, and an emptied list
/// loses the whitespace before its closing token, so `(\n    $a\n)` becomes
/// `()`.
pub fn remove_items<'a>(
    arena: &'a Arena,
    items: &mut Option<Vec<'a, Node<'a>>>,
    separators: &mut Option<Vec<'a, &'a Token<'a>>>,
    close_token: &mut Option<&'a Token<'a>>,
    drop: &[usize],
) {
    let Some(items) = items else {
        return;
    };
    let separator_list = separators.get_or_insert_with(|| Vec::new_in(arena));
    let has_trailing_separator = !items.is_empty() && separator_list.len() == items.len();

    let mut indexes = drop.to_vec();
    indexes.sort_unstable();
    indexes.dedup();
    for &index in indexes.iter().rev() {
        if index >= items.len() {
            continue;
        }
        if index == 0
            && items.len() > 1
            && let Some(own) = leading_token(&items[0])
            && leading_token(&items[1]).is_some()
        {
            set_leading_trivia(arena, &mut items[1], own.free_floating);
        }
        if index < items.len() - 1 || has_trailing_separator {
            separator_list.remove(index);
        } else if index > 0 {
            separator_list.remove(index - 1);
        }
        items.remove(index);
    }

    if items.is_empty() {
        separator_list.clear();
        if let Some(close) = close_token
            && whitespace_only(close.free_floating)
        {
            *close = tokens::with_trivia(arena, close, None);
        }
    }
}
