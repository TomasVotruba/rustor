//! Drops the trailing comma of a list.

use php_parser::ast::{Arena, Vec};
use php_parser::token::Token;

use crate::rule::internal::tokens;

/// Drops the comma after the last of item_count items, its surrounding
/// whitespace and comments moving before the closing token, reporting false
/// when there was no trailing comma.
pub fn remove_trailing_comma<'a>(
    arena: &'a Arena,
    separators: &mut Vec<'a, &'a Token<'a>>,
    item_count: usize,
    closing: &mut Option<&'a Token<'a>>,
) -> bool {
    if item_count == 0 || separators.len() != item_count {
        return false;
    }
    let Some(closing_token) = *closing else {
        return false;
    };
    let comma = separators[item_count - 1];
    if comma.bytes() != b"," {
        return false;
    }
    let mut trivia: std::vec::Vec<Token<'a>> = comma.free_floating.unwrap_or_default().to_vec();
    trivia.extend_from_slice(closing_token.free_floating.unwrap_or_default());
    let trivia: Option<&'a [Token<'a>]> = if trivia.is_empty() {
        None
    } else {
        Some(arena.alloc_slice_copy(&trivia))
    };
    *closing = Some(tokens::with_trivia(arena, closing_token, trivia));
    separators.truncate(item_count - 1);
    true
}
