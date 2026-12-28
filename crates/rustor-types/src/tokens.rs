//! Builds the tokens of new nodes and judges the trivia hanging off a token.
//! Tokens are shared and immutable, so a changed token is a new one.

use php_parser::ast::Arena;
use php_parser::token::{Token, TokenId};

/// Whitespace and comments printed ahead of a token.
pub type Trivia<'a> = Option<&'a [Token<'a>]>;

/// A token with no trivia.
pub fn token<'a>(arena: &'a Arena, id: TokenId, value: &str) -> &'a Token<'a> {
    let text: &'a str = arena.alloc_str(value);
    arena.alloc(Token {
        id,
        value: Some(text.as_bytes()),
        position: None,
        free_floating: None,
    })
}

/// A single-character token such as `,` with no trivia.
pub fn char_token<'a>(arena: &'a Arena, character: u8) -> &'a Token<'a> {
    let value: &'a [u8] = arena.alloc_slice_copy(&[character]);
    arena.alloc(Token {
        id: TokenId::char(character),
        value: Some(value),
        position: None,
        free_floating: None,
    })
}

/// The token with other trivia ahead of it.
pub fn with_trivia<'a>(arena: &'a Arena, token: &Token<'a>, trivia: Trivia<'a>) -> &'a Token<'a> {
    arena.alloc(Token {
        free_floating: trivia,
        ..*token
    })
}

/// The token with another text.
pub fn with_value<'a>(arena: &'a Arena, token: &Token<'a>, value: &str) -> &'a Token<'a> {
    let text: &'a str = arena.alloc_str(value);
    arena.alloc(Token {
        value: Some(text.as_bytes()),
        ..*token
    })
}

/// How many of the leading trivia sit on the line of the code before them.
pub fn same_line_trivia(trivia: &[Token<'_>]) -> usize {
    let Some(index) = trivia.iter().position(|each| each.bytes().contains(&b'\n')) else {
        return trivia.len();
    };
    // a comment holding the line break starts on that line still
    index + usize::from(trivia[index].id != TokenId::T_WHITESPACE)
}

/// Trivia of one whitespace token.
pub fn whitespace<'a>(arena: &'a Arena, text: &str) -> Trivia<'a> {
    let text: &'a str = arena.alloc_str(text);
    Some(arena.alloc_slice_copy(&[Token {
        id: TokenId::T_WHITESPACE,
        value: Some(text.as_bytes()),
        position: None,
        free_floating: None,
    }]))
}

/// Whether the trivia holds whitespace alone, no comment.
pub fn whitespace_only(trivia: Trivia<'_>) -> bool {
    trivia
        .unwrap_or_default()
        .iter()
        .all(|each| each.id == TokenId::T_WHITESPACE)
}
