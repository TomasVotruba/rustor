//! The trivia handling shared by the rules that split a grouped declaration (`const A = 1, B = 2;`,
//! `public $a, $b;`) into one declaration per item.

use php_parser::ast::Arena;
use php_parser::token::{Token, TokenId};

use super::tokens::{self, Trivia};

/// The leading trivia for a declaration printed right after the one carrying original: the same
/// comments and indentation, with a leading blank line collapsed to a single line break.
pub fn sibling_trivia<'a>(arena: &'a Arena, original: Trivia<'a>) -> Trivia<'a> {
    let original = original.unwrap_or_default();
    let mut trivia: std::vec::Vec<Token<'a>> = std::vec::Vec::with_capacity(original.len() + 1);
    for (index, free_floating) in original.iter().enumerate() {
        let mut copied = *free_floating;
        if index == 0 && copied.id == TokenId::T_WHITESPACE {
            let value = copied.value.unwrap_or_default();
            let value: &'a [u8] = match value.iter().rposition(|&byte| byte == b'\n') {
                Some(newline) => &value[newline..],
                None => b"\n",
            };
            copied.value = Some(value);
        }
        trivia.push(copied);
    }
    if trivia.first().is_none_or(|first| first.id != TokenId::T_WHITESPACE) {
        let newline = tokens::token(arena, TokenId::T_WHITESPACE, "\n");
        trivia.insert(0, *newline);
    }
    Some(arena.alloc_slice_copy(&trivia))
}

/// The trivia between a declaration's keyword and its single item, given the first item's original
/// trivia: a copy of it, or a single space when the group put its items on lines of their own.
pub fn item_trivia<'a>(arena: &'a Arena, original: Trivia<'a>) -> Trivia<'a> {
    let original = original.unwrap_or_default();
    let breaks_line = original
        .iter()
        .any(|each| each.id == TokenId::T_WHITESPACE && each.bytes().contains(&b'\n'));
    if breaks_line {
        return tokens::whitespace(arena, " ");
    }
    Some(original)
}

/// A fresh `;` token with no trivia.
pub fn semicolon<'a>(arena: &'a Arena) -> &'a Token<'a> {
    tokens::char_token(arena, b';')
}
