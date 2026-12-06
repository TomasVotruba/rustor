//! Statement edits shared by the rules that rewrite code into an older form.

use php_parser::ast::{Arena, StmtExpression};

use super::tokens;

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
