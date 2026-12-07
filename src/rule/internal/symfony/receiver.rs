//! Renames identifiers.

use php_parser::ast::{Arena, Node};

use crate::rule::internal::tokens;

/// Sets an identifier to a new name.
pub fn rename<'a>(arena: &'a Arena, identifier: &mut Node<'a>, name: &str) -> bool {
    let Node::Identifier(typed) = identifier else {
        return false;
    };
    let value: &'a str = arena.alloc_str(name);
    typed.value = Some(value.as_bytes());
    if let Some(token) = typed.identifier_tkn {
        typed.identifier_tkn = Some(tokens::with_value(arena, token, name));
    }
    true
}
