//! Reads and narrows the modifiers of a class member for the privatize rules.

use php_parser::ast::{Arena, Node, Vec};
use php_parser::token::TokenId;

use super::nodeutil::text;
use super::tokens;

/// Whether the modifiers hold the named one, case-insensitively.
pub fn has_modifier(modifiers: Option<&[Node<'_>]>, name: &str) -> bool {
    modifiers.unwrap_or_default().iter().any(|modifier| {
        matches!(modifier, Node::Identifier(identifier) if text(identifier.value).eq_ignore_ascii_case(name))
    })
}

/// The visibility the modifiers declare, "public" when none, as PHP does.
pub fn visibility(modifiers: Option<&[Node<'_>]>) -> &'static str {
    for modifier in modifiers.unwrap_or_default() {
        let Node::Identifier(identifier) = modifier else {
            continue;
        };
        match text(identifier.value).to_ascii_lowercase().as_str() {
            "public" => return "public",
            "protected" => return "protected",
            "private" => return "private",
            _ => {}
        }
    }
    "public"
}

/// Flips the protected modifier to private, keeping the token's trivia.
pub fn privatize<'a>(arena: &'a Arena, modifiers: Option<&mut Vec<'a, Node<'a>>>) {
    for modifier in modifiers.into_iter().flatten() {
        let Node::Identifier(identifier) = modifier else {
            continue;
        };
        if !text(identifier.value).eq_ignore_ascii_case("protected") {
            continue;
        }
        let private = tokens::token(arena, TokenId::T_PRIVATE, "private");
        identifier.value = private.value;
        if let Some(token) = identifier.identifier_tkn {
            identifier.identifier_tkn = Some(tokens::with_trivia(arena, private, token.free_floating));
        }
        return;
    }
}

/// Drops every modifier whose lowercased name matches, handing a dropped first
/// modifier's leading trivia to the one that moves into first place.
pub fn remove_modifiers<'a>(
    arena: &'a Arena,
    modifiers: Option<&mut Vec<'a, Node<'a>>>,
    matches: &dyn Fn(&str) -> bool,
) {
    let Some(modifiers) = modifiers else {
        return;
    };
    let mut index = 0;
    while index < modifiers.len() {
        let Node::Identifier(identifier) = &modifiers[index] else {
            index += 1;
            continue;
        };
        if !matches(&text(identifier.value).to_ascii_lowercase()) {
            index += 1;
            continue;
        }
        let dropped = identifier.identifier_tkn;
        if index == 0
            && let Some(dropped) = dropped
            && let Some(Node::Identifier(next)) = modifiers.get_mut(1)
            && let Some(next_token) = next.identifier_tkn
        {
            next.identifier_tkn = Some(tokens::with_trivia(arena, next_token, dropped.free_floating));
        }
        modifiers.remove(index);
    }
}
