//! Adds an interface to a class's implements clause.

use php_parser::ast::{Arena, StmtClass, Vec};
use php_parser::token::TokenId;

use super::snippet::space;
use crate::rule::internal::nodeutil::fully_qualified_name;
use crate::rule::internal::tokens;

/// Lists the fully qualified interface last in the class's implements clause, opening the clause when the class has
/// none.
pub fn add_implements<'a>(arena: &'a Arena, class: &mut StmtClass<'a>, interface_name: &str) {
    let implemented = fully_qualified_name(arena, interface_name, space(arena));
    if class.implements.as_ref().is_none_or(|list| list.is_empty()) {
        let keyword = tokens::token(arena, TokenId::T_IMPLEMENTS, "implements");
        class.implements_tkn = Some(tokens::with_trivia(arena, keyword, space(arena)));
        let mut list = Vec::new_in(arena);
        list.push(implemented);
        class.implements = Some(list);
        class.implements_separator_tkns = None;
        return;
    }
    class
        .implements_separator_tkns
        .get_or_insert_with(|| Vec::new_in(arena))
        .push(tokens::char_token(arena, b','));
    if let Some(list) = class.implements.as_mut() {
        list.push(implemented);
    }
}
