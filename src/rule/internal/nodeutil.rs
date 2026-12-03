//! Small reads and builders over single nodes.

use php_parser::ast::{Arena, Identifier, IntoNode, NameFullyQualified, NamePart, Node, Vec};
use php_parser::token::TokenId;

use super::nodewalk::{leading_token, set_leading_trivia};
use super::tokens::{self, Trivia};

/// Text of node or token bytes, empty when they are not UTF-8.
pub fn text<'a>(bytes: Option<&'a [u8]>) -> &'a str {
    std::str::from_utf8(bytes.unwrap_or_default()).unwrap_or_default()
}

/// The value of an identifier node.
pub fn identifier_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    match node {
        Some(Node::Identifier(identifier)) => Some(text(identifier.value)),
        _ => None,
    }
}

/// Builds an identifier of the given token kind.
pub fn identifier<'a>(arena: &'a Arena, id: TokenId, name: &str) -> Node<'a> {
    let token = tokens::token(arena, id, name);
    Identifier {
        identifier_tkn: Some(token),
        value: token.value,
        ..Default::default()
    }
    .node(arena)
}

/// Builds a name part, with trivia ahead of it.
pub fn name_part<'a>(arena: &'a Arena, name: &str, trivia: Trivia<'a>) -> Node<'a> {
    let token = tokens::with_trivia(arena, tokens::token(arena, TokenId::T_STRING, name), trivia);
    NamePart {
        string_tkn: Some(token),
        value: token.value,
        ..Default::default()
    }
    .node(arena)
}

/// Builds a `\Vendor\Name` node for name, with or without its leading
/// separator, with trivia ahead of it.
pub fn fully_qualified_name<'a>(arena: &'a Arena, name: &str, trivia: Trivia<'a>) -> Node<'a> {
    let mut parts = Vec::new_in(arena);
    for segment in name.strip_prefix('\\').unwrap_or(name).split('\\') {
        let value: &'a str = arena.alloc_str(segment);
        parts.push(
            NamePart {
                value: Some(value.as_bytes()),
                ..Default::default()
            }
            .node(arena),
        );
    }
    let separator = tokens::token(arena, TokenId::T_NS_SEPARATOR, "\\");
    NameFullyQualified {
        ns_separator_tkn: Some(tokens::with_trivia(arena, separator, trivia)),
        parts: Some(parts),
        ..Default::default()
    }
    .node(arena)
}

/// Hands the whitespace and comments before from over to to, for a node that
/// takes from's place.
pub fn move_leading_trivia<'a>(arena: &'a Arena, from: &Node<'a>, to: &mut Node<'a>) {
    if let Some(from_token) = leading_token(from) {
        set_leading_trivia(arena, to, from_token.free_floating);
    }
}
