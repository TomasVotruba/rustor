//! Places new statements around an existing one.

use php_parser::ast::{Arena, Node, StmtExpression, Vec};
use php_parser::token::TokenId;

use crate::rule::internal::nodewalk::{leading_token, set_leading_trivia};
use crate::rule::internal::snippet::parse_statements;
use crate::rule::internal::tokens;

/// Parses code as statements to put on the lines after a statement at the
/// given indentation, the code written with that indentation past its first
/// line.
pub fn statements_after<'a>(arena: &'a Arena, code: &str, indent: &str) -> Option<Vec<'a, Node<'a>>> {
    let mut statements = parse_statements(arena, code)?;
    if let Some(first) = statements.first_mut()
        && leading_token(first).is_some()
    {
        set_leading_trivia(arena, first, tokens::whitespace(arena, &format!("\n{indent}")));
    }
    Some(statements)
}

/// Strips a `?>` the parser folded into the semicolon of a statement and
/// returns it, so statements put after it can carry it instead.
pub fn take_close_tag<'a>(arena: &'a Arena, statement: &mut StmtExpression<'a>) -> String {
    let Some(semicolon) = statement.semi_colon_tkn else {
        return String::new();
    };
    let value = semicolon.value.unwrap_or_default();
    if value.len() <= 1 || value[0] != b';' {
        return String::new();
    }
    let tail = String::from_utf8_lossy(&value[1..]).into_owned();
    statement.semi_colon_tkn = Some(tokens::with_value(arena, semicolon, ";"));
    tail
}

/// Puts each statement put before statement on a line of its own; statement
/// keeps its leading blank lines and comments, as Rector prints it. False when
/// statement opens the file or one of before holds no token.
pub fn place_before<'a>(arena: &'a Arena, statement: &Node<'a>, before: &mut [Node<'a>], indent: &str) -> bool {
    let Some(leading) = leading_token(statement) else {
        return false;
    };
    if leading
        .free_floating
        .unwrap_or_default()
        .iter()
        .any(|trivia| trivia.id == TokenId::T_OPEN_TAG)
    {
        return false;
    }
    for inserted in before {
        if leading_token(inserted).is_none() {
            return false;
        }
        set_leading_trivia(arena, inserted, tokens::whitespace(arena, &format!("\n{indent}")));
    }
    true
}
