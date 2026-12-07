//! Drops a keyword from a modifier list.

use php_parser::ast::{Arena, Node, Vec};

use crate::rule::internal::nodeutil::text;
use crate::rule::internal::tokens;

/// Drops the named keyword from a modifier list, reporting whether it was
/// there. A dropped first modifier hands its leading whitespace to the one that
/// moves into first place, so the indentation survives.
pub fn remove_modifier<'a>(arena: &'a Arena, modifiers: &mut Vec<'a, Node<'a>>, name: &str) -> bool {
    let Some(index) = modifiers.iter().position(
        |modifier| matches!(modifier, Node::Identifier(identifier) if text(identifier.value).eq_ignore_ascii_case(name)),
    ) else {
        return false;
    };
    if index == 0
        && modifiers.len() > 1
        && let Node::Identifier(removed) = &modifiers[0]
        && let Some(removed_token) = removed.identifier_tkn
        && let Node::Identifier(next) = &mut modifiers[1]
        && let Some(next_token) = next.identifier_tkn
    {
        next.identifier_tkn = Some(tokens::with_trivia(arena, next_token, removed_token.free_floating));
    }
    modifiers.remove(index);
    true
}
