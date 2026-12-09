//! Reports and inserts the explicit visibility PSR-12 requires on a class member.

use php_parser::ast::{Arena, Node, Vec};
use php_parser::token::{Token, TokenId};

use super::nodeutil::{identifier, text};
use super::tokens;

/// Whether the modifiers already declare a visibility, case-insensitively.
pub fn has(modifiers: Option<&[Node<'_>]>) -> bool {
    modifiers
        .unwrap_or_default()
        .iter()
        .any(|modifier| is_keyword(modifier, &["public", "protected", "private"]))
}

/// Adds `public` in its PSR-12 place: after any `abstract`/`final`, before everything else. A leading `public`
/// takes over the indentation of the first modifier, or of leading_token when there are none, which is then set off
/// by a single space.
pub fn insert<'a>(
    arena: &'a Arena,
    modifiers: &mut Option<Vec<'a, Node<'a>>>,
    leading_token: Option<&mut Option<&'a Token<'a>>>,
) {
    let list = modifiers.get_or_insert_with(|| Vec::new_in(arena));
    let mut insert_at = 0;
    while insert_at < list.len() && is_keyword(&list[insert_at], &["abstract", "final"]) {
        insert_at += 1;
    }

    let mut public = identifier(arena, TokenId::T_PUBLIC, "public");
    let single_space = tokens::whitespace(arena, " ");
    let public_trivia = if insert_at == 0 {
        let anchor = match list.first_mut() {
            Some(Node::Identifier(first)) => Some(&mut first.identifier_tkn),
            _ => leading_token,
        };
        match anchor {
            Some(Some(token)) => {
                let trivia = token.free_floating;
                *token = tokens::with_trivia(arena, token, single_space);
                trivia
            }
            _ => None,
        }
    } else {
        single_space
    };
    if let Node::Identifier(public) = &mut public
        && let Some(token) = public.identifier_tkn
    {
        public.identifier_tkn = Some(tokens::with_trivia(arena, token, public_trivia));
    }
    list.insert(insert_at, public);
}

/// Whether the modifier is an identifier matching one of the keywords, case-insensitively.
fn is_keyword(modifier: &Node<'_>, keywords: &[&str]) -> bool {
    let Node::Identifier(identifier) = modifier else {
        return false;
    };
    let value = text(identifier.value);
    keywords.iter().any(|keyword| value.eq_ignore_ascii_case(keyword))
}

/// Replaces the visibility keyword of the modifiers, or adds one in its PSR-12 place when they declare none.
pub fn set<'a>(
    arena: &'a Arena,
    modifiers: &mut Option<Vec<'a, Node<'a>>>,
    leading_token: Option<&mut Option<&'a Token<'a>>>,
    keyword: &str,
) {
    if !has(modifiers.as_deref()) {
        insert(arena, modifiers, leading_token);
    }
    for modifier in modifiers.iter_mut().flatten() {
        let Node::Identifier(identifier) = modifier else {
            continue;
        };
        let current = text(identifier.value);
        if !["public", "protected", "private"]
            .iter()
            .any(|each| current.eq_ignore_ascii_case(each))
        {
            continue;
        }
        let value: &'a str = arena.alloc_str(keyword);
        identifier.value = Some(value.as_bytes());
        if let Some(token) = identifier.identifier_tkn {
            identifier.identifier_tkn = Some(tokens::with_value(arena, token, keyword));
        }
    }
}
