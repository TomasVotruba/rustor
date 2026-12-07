//! Moves code written as source between indentation levels.

use php_parser::ast::{Arena, IntoNode, Node, StmtNop, Vec};
use php_parser::token::{Token, TokenId};
use php_parser::version::Version;
use php_parser::visitor::printer::{Printer, PrinterState};
use php_parser::{Config, parse};

use crate::rule::internal::nodewalk::{clone, indentation, leading_token, reindent, set_leading_trivia, token_text};
use crate::rule::internal::tokens;

/// Prints a node as written, without its leading whitespace, its lines moved
/// from indent to the left margin so it can be placed in new code. A node
/// holding a multi-line string or heredoc gives none, as moving its lines would
/// change the string.
pub fn reindented_source<'a>(arena: &'a Arena, node: &Node<'a>, indent: &str) -> Option<String> {
    if token_text(node).contains('\n') {
        return None;
    }
    let mut copy = clone(arena, node);
    set_leading_trivia(arena, &mut copy, None);
    reindent(arena, &mut copy, indent, "");
    let mut printer = Printer::new(std::vec::Vec::new()).with_state(PrinterState::Php);
    printer.print(&copy).ok()?;
    let printed = String::from_utf8_lossy(&printer.into_inner()).into_owned();
    Some(printed.trim_start_matches([' ', '\t', '\r', '\n']).to_string())
}

/// Parses code written at the left margin into statements at the indentation
/// of the statement they replace: the first takes over its leading whitespace
/// and comments. The code must hold no multi-line string, see
/// [`reindented_source`].
pub fn statements_replacing<'a>(arena: &'a Arena, code: &str, replaced: &Node<'a>) -> Option<Vec<'a, Node<'a>>> {
    let indent = indentation(replaced);
    let lines: std::vec::Vec<String> = code
        .split('\n')
        .map(|line| {
            if line.is_empty() {
                String::new()
            } else {
                format!("{indent}{line}")
            }
        })
        .collect();
    let source: &'a str = arena.alloc_str(&format!("<?php\n{}", lines.join("\n")));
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
    if statements.is_empty() {
        return None;
    }

    let leading = leading_token(replaced).and_then(|token| token.free_floating);
    for (index, statement) in statements.iter_mut().enumerate() {
        let mut trivia = tokens::whitespace(arena, &format!("\n{indent}"));
        if index == 0 && leading.is_some_and(|leading| !leading.is_empty()) {
            trivia = leading;
        }
        set_leading_trivia(arena, statement, trivia);
    }
    keep_close_tag(arena, &mut statements, replaced);
    Some(statements)
}

/// Carries a `?>` the parser glued to the replaced statement's semicolon over
/// to the last statement, or to a statement of its own when the last one ends
/// in a brace.
fn keep_close_tag<'a>(arena: &'a Arena, statements: &mut Vec<'a, Node<'a>>, replaced: &Node<'a>) {
    let Some(semicolon) = semicolon_of(replaced) else {
        return;
    };
    if semicolon.bytes() == b";" {
        return;
    }
    if let Some(last) = statements.last_mut().and_then(semicolon_slot)
        && let Some(last_token) = *last
    {
        *last = Some(arena.alloc(Token {
            value: semicolon.value,
            ..*last_token
        }));
        return;
    }
    let value = String::from_utf8_lossy(semicolon.bytes()).into_owned();
    let rest = value.strip_prefix(';').unwrap_or(&value);
    let close_tag = rest.trim_start_matches([' ', '\t', '\r', '\n']);
    let close = tokens::token(arena, TokenId::char(b';'), close_tag);
    let close = tokens::with_trivia(
        arena,
        close,
        tokens::whitespace(arena, &rest[..rest.len() - close_tag.len()]),
    );
    statements.push(
        StmtNop {
            semi_colon_tkn: Some(close),
            ..Default::default()
        }
        .node(arena),
    );
}

fn semicolon_of<'a>(statement: &Node<'a>) -> Option<&'a Token<'a>> {
    match statement {
        Node::StmtExpression(typed) => typed.semi_colon_tkn,
        Node::StmtReturn(typed) => typed.semi_colon_tkn,
        _ => None,
    }
}

fn semicolon_slot<'t, 'a>(statement: &'t mut Node<'a>) -> Option<&'t mut Option<&'a Token<'a>>> {
    match statement {
        Node::StmtExpression(typed) => Some(&mut typed.semi_colon_tkn),
        Node::StmtReturn(typed) => Some(&mut typed.semi_colon_tkn),
        _ => None,
    }
}
