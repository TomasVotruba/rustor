//! Parses single statements.

use php_parser::ast::{Arena, Node};

use crate::rule::internal::nodewalk::set_leading_trivia;
use crate::rule::internal::snippet::parse_statements;

/// Parses one PHP statement, with no leading whitespace.
pub fn parse_statement<'a>(arena: &'a Arena, code: &str) -> Option<Node<'a>> {
    let mut statements = parse_statements(arena, code)?;
    if statements.len() != 1 {
        return None;
    }
    let mut statement = statements.pop()?;
    set_leading_trivia(arena, &mut statement, None);
    Some(statement)
}
