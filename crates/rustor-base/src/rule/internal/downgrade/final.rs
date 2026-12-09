//! Moves a `final` modifier off a property into a `@final` tag.

use php_parser::ast::{Arena, Node, Vec};
use php_parser::token::Token;

use crate::rule::internal::docblock::{add_tags, count_tags, doc_comment};
use crate::rule::internal::readonlymembers::has_modifier;
use crate::rule::internal::tokens;

use super::modifier::remove_modifier;

/// Drops a `final` modifier from a property or promoted parameter, reporting
/// whether there was one. Its leading trivia passes to the next modifier; a
/// lone `final` becomes `public`, the visibility it implied.
pub fn remove_final_modifier<'a>(arena: &'a Arena, modifiers: &mut Vec<'a, Node<'a>>) -> bool {
    if !has_modifier(Some(modifiers), "final") {
        return false;
    }
    if modifiers.len() == 1 {
        if let Node::Identifier(modifier) = &mut modifiers[0] {
            let public: &'a str = arena.alloc_str("public");
            modifier.value = Some(public.as_bytes());
            if let Some(token) = modifier.identifier_tkn {
                modifier.identifier_tkn = Some(tokens::with_value(arena, token, "public"));
            }
        }
        return true;
    }
    remove_modifier(arena, modifiers, "final");
    true
}

/// Adds `@final` to the docblock on the carrier unless it has one. A carrier
/// with no whitespace before it gets the docblock at indent.
pub fn add_final_tag<'a>(arena: &'a Arena, carrier: Option<&mut &'a Token<'a>>, indent: &str) {
    let Some(carrier) = carrier else {
        return;
    };
    if let Some((_, comment)) = doc_comment(Some(carrier))
        && count_tags(comment, "@final") > 0
    {
        return;
    }
    if carrier.free_floating.is_none_or(<[Token<'a>]>::is_empty) {
        *carrier = tokens::with_trivia(arena, carrier, tokens::whitespace(arena, &format!("\n{indent}")));
        add_tags(arena, Some(&mut *carrier), &["@final"]);
        let rest: &'a [Token<'a>] = carrier.free_floating.map(|trivia| &trivia[1..]).unwrap_or_default();
        *carrier = tokens::with_trivia(arena, carrier, Some(rest));
        return;
    }
    add_tags(arena, Some(carrier), &["@final"]);
}

#[cfg(test)]
mod tests {
    use php_parser::token::TokenId;

    use super::add_final_tag;
    use crate::rule::internal::tokens;

    #[test]
    fn add_final_tag_writes_a_docblock_at_the_indent() {
        let arena = php_parser::ast::Arena::new();
        let mut carrier = tokens::token(&arena, TokenId::T_PUBLIC, "public");
        add_final_tag(&arena, Some(&mut carrier), "    ");
        let trivia: Vec<&str> = carrier
            .free_floating
            .unwrap_or_default()
            .iter()
            .map(|token| std::str::from_utf8(token.bytes()).unwrap_or_default())
            .collect();
        assert_eq!(trivia, ["/**\n     * @final\n     */", "\n    "]);
    }
}
