//! Parses PHP source written by a rule into nodes to splice into a tree, and
//! prints nodes back to source.

use php_parser::ast::{Arena, Node, Vec};
use php_parser::token::{Token, TokenId};
use php_parser::version::Version;
use php_parser::visitor::printer::{Printer, PrinterState};
use php_parser::{Config, parse};

use super::nodewalk::{leading_token, set_leading_trivia};
use super::tokens::Trivia;

/// Parses PHP expression source into a node with no leading trivia.
pub fn parse_expression<'a>(arena: &'a Arena, code: &str) -> Option<Node<'a>> {
    let mut statements = parse_statements(arena, &format!("{code};"))?;
    if statements.len() != 1 {
        return None;
    }
    let Some(Node::StmtExpression(expression)) = statements.pop() else {
        return None;
    };
    let mut expr = expression.expr.take()?;
    set_leading_trivia(arena, &mut expr, None);
    Some(expr)
}

/// Parses PHP statement source, written with its leading line breaks and
/// indentation, into nodes ready to splice into a statement list. The first
/// statement leads with the code's own whitespace, not the `<?php ` the parse
/// needs.
pub fn parse_statements<'a>(arena: &'a Arena, code: &str) -> Option<Vec<'a, Node<'a>>> {
    let source: &'a str = arena.alloc_str(&format!("<?php {code}"));
    let config = Config {
        version: Some(Version::new(8, 5)),
    };
    let result = parse(arena, source.as_bytes(), config).ok()?;
    if !result.errors.is_empty() {
        return None;
    }
    let Some(Node::Root(root)) = result.root else {
        return None;
    };
    let mut statements = root.stmts.take()?;
    let first = statements.first_mut()?;
    if let Some(leading) = leading_token(first) {
        let trivia = drop_open_tag(arena, leading.free_floating);
        set_leading_trivia(arena, first, trivia);
    }
    Some(statements)
}

/// Removes the `<?php` and the one space after it from the trivia ahead of the
/// first statement.
fn drop_open_tag<'a>(arena: &'a Arena, trivia: Trivia<'a>) -> Trivia<'a> {
    let items = trivia.unwrap_or_default();
    let Some(open_tag) = items.first() else {
        return trivia;
    };
    if open_tag.id != TokenId::T_OPEN_TAG {
        return trivia;
    }
    let rest = &items[1..];
    if let Some(space) = rest.first()
        && space.id == TokenId::T_WHITESPACE
    {
        let value = space.bytes();
        let trimmed = value.strip_prefix(b" ").unwrap_or(value);
        if trimmed.is_empty() {
            return Some(&rest[1..]);
        }
        let mut kept = rest.to_vec();
        kept[0] = Token {
            value: Some(arena.alloc_slice_copy(trimmed)),
            ..*space
        };
        return Some(arena.alloc_slice_copy(&kept));
    }
    Some(rest)
}

/// Gives a new node the leading trivia of the node it replaces, so the space
/// or comment before it survives.
pub fn replacement<'a>(arena: &'a Arena, mut replacement: Node<'a>, replaced: &Node<'a>) -> Node<'a> {
    let trivia = leading_token(replaced).and_then(|leading| leading.free_floating);
    set_leading_trivia(arena, &mut replacement, trivia);
    replacement
}

/// Renders a node as source, without its surrounding whitespace.
pub fn print(node: &Node<'_>) -> String {
    let mut printer = Printer::new(std::vec::Vec::new()).with_state(PrinterState::Php);
    if printer.print(node).is_err() {
        return String::new();
    }
    String::from_utf8_lossy(&printer.into_inner()).trim().to_string()
}
