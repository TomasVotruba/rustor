//! Small builders of trivia and parameters.

use php_parser::ast::{Arena, Node};

use crate::rule::internal::nodewalk::set_leading_trivia;
use crate::rule::internal::snippet::parse_statements;
use crate::rule::internal::tokens::{self, Trivia};

/// Parses code as one function parameter.
pub fn parse_parameter<'a>(arena: &'a Arena, code: &str) -> Option<Node<'a>> {
    let mut statements = parse_statements(arena, &format!("function f({code}) {{}}"))?;
    if statements.len() != 1 {
        return None;
    }
    let Some(Node::StmtFunction(function)) = statements.pop() else {
        return None;
    };
    let mut parameters = function.params.take()?;
    if parameters.len() != 1 {
        return None;
    }
    parameters
        .pop()
        .filter(|parameter| matches!(parameter, Node::Parameter(_)))
}

/// Replaces the trivia before the first token of node.
pub fn set_leading<'a>(arena: &'a Arena, node: &mut Node<'a>, trivia: Trivia<'a>) {
    set_leading_trivia(arena, node, trivia);
}

/// A single space of trivia.
pub fn space(arena: &Arena) -> Trivia<'_> {
    tokens::whitespace(arena, " ")
}

/// Whether a resolved name is the expected fully qualified one.
pub fn is_name(resolved: &str, expected: &str) -> bool {
    !resolved.is_empty()
        && resolved
            .strip_prefix('\\')
            .unwrap_or(resolved)
            .eq_ignore_ascii_case(expected.strip_prefix('\\').unwrap_or(expected))
}
