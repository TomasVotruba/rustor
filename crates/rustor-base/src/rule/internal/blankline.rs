//! Drops the blank lines between statements, the way php-parser lays out
//! statements it prints afresh.

use php_parser::ast::{Arena, Node};
use php_parser::token::{Token, TokenId};
use php_parser::visitor::leading::leading_token_mut;

use super::nodewalk::{indentation, inspect_mut};
use super::tokens;

/// Drops the blank lines ahead of each statement of a list and ahead of the
/// token closing it: one line break per statement, a comment kept on its own
/// line.
pub fn collapse<'a>(arena: &'a Arena, statements: &mut [Node<'a>], closing: &mut Option<&'a Token<'a>>) {
    for statement in statements {
        if let Some(slot) = leading_token_mut(statement) {
            collapse_token(arena, slot);
        }
    }
    if let Some(slot) = closing {
        collapse_token(arena, slot);
    }
}

/// Drops the blank lines between the statements of every statement list,
/// class body and closure body under the node, and before their closing
/// braces, the way Rector's printer lays out a node it reprints.
pub fn collapse_tree<'a>(arena: &'a Arena, node: &mut Node<'a>) {
    inspect_mut(node, &mut |node| {
        let (statements, closing) = match node {
            Node::StmtStmtList(typed) => (&mut typed.stmts, &mut typed.close_curly_bracket_tkn),
            Node::StmtClass(typed) => (&mut typed.stmts, &mut typed.close_curly_bracket_tkn),
            Node::StmtTrait(typed) => (&mut typed.stmts, &mut typed.close_curly_bracket_tkn),
            Node::ExprClosure(typed) => (&mut typed.stmts, &mut typed.close_curly_bracket_tkn),
            _ => return true,
        };
        collapse(arena, statements.as_deref_mut().unwrap_or_default(), closing);
        true
    });
}

fn collapse_token<'a>(arena: &'a Arena, slot: &mut &'a Token<'a>) {
    let Some(trivia) = slot.free_floating else {
        return;
    };
    let mut changed = false;
    let mut rewritten = trivia.to_vec();
    let mut after_line_comment = false;
    for item in &mut rewritten {
        let value = item.bytes();
        if item.id != TokenId::T_WHITESPACE {
            after_line_comment = value.ends_with(b"\n");
            continue;
        }
        let last_break = value.iter().rposition(|&byte| byte == b'\n');
        match last_break {
            Some(index) if after_line_comment => {
                item.value = Some(&value[index + 1..]);
                changed = true;
            }
            Some(index) if index > 0 && value.iter().filter(|&&byte| byte == b'\n').count() > 1 => {
                let line_break: &[u8] = if value[index - 1] == b'\r' { b"\r\n" } else { b"\n" };
                let collapsed: &'a [u8] = arena.alloc_slice_copy(&[line_break, &value[index + 1..]].concat());
                item.value = Some(collapsed);
                changed = true;
            }
            _ => {}
        }
        after_line_comment = false;
    }
    if changed {
        let rewritten: &'a [Token<'a>] = arena.alloc_slice_copy(&rewritten);
        *slot = tokens::with_trivia(arena, slot, Some(rewritten));
    }
}

/// Widens the single line break ahead of a statement into a blank line. A
/// statement already after a blank line, on the line of the previous one or
/// led by anything but whitespace and comments is left alone.
pub fn insert_before<'a>(arena: &'a Arena, statement: &mut Node<'a>) {
    let Some(slot) = leading_token_mut(statement) else {
        return;
    };
    let trivia = slot.free_floating.unwrap_or_default();
    let mut break_index = None;
    let mut line_breaks = 0;
    for (index, item) in trivia.iter().enumerate() {
        if item.id == TokenId::T_COMMENT || item.id == TokenId::T_DOC_COMMENT {
            break;
        }
        if item.id != TokenId::T_WHITESPACE {
            return;
        }
        let count = item.bytes().iter().filter(|&&byte| byte == b'\n').count();
        if count > 0 && break_index.is_none() {
            break_index = Some(index);
        }
        line_breaks += count;
    }
    let (1, Some(token_index)) = (line_breaks, break_index) else {
        return;
    };
    let value = trivia[token_index].bytes();
    let Some(mut at) = value.iter().position(|&byte| byte == b'\n') else {
        return;
    };
    let mut line_break: &[u8] = b"\n";
    if at > 0 && value[at - 1] == b'\r' {
        at -= 1;
        line_break = b"\r\n";
    }
    let widened: &'a [u8] = arena.alloc_slice_copy(&[&value[..at], line_break, &value[at..]].concat());
    let mut rewritten = trivia.to_vec();
    rewritten[token_index].value = Some(widened);
    let rewritten: &'a [Token<'a>] = arena.alloc_slice_copy(&rewritten);
    *slot = tokens::with_trivia(arena, slot, Some(rewritten));
}

/// Drops the blank lines ahead of one statement.
pub fn collapse_before<'a>(arena: &'a Arena, statement: &mut Node<'a>) {
    if let Some(slot) = leading_token_mut(statement) {
        collapse_token(arena, slot);
    }
}

/// Lays out the statement php-parser's printer adds where a rule removed more statements than it put back,
/// the statement holding the leading trivia of the first one removed. Below a kept statement it goes on the
/// next line; opening the list it keeps the whitespace ahead of the first removed one, and the statement after
/// it goes right below it ([`close_up`]). The comments stay with `comments`, for a rule that mirrors them.
pub fn place_added<'a>(arena: &'a Arena, statement: &mut Node<'a>, opens_list: bool, comments: bool) {
    let indent = indentation(statement);
    let Some(slot) = leading_token_mut(statement) else {
        return;
    };
    let trivia = slot.free_floating.unwrap_or_default();
    let split = trivia
        .iter()
        .position(|token| token.id != TokenId::T_WHITESPACE)
        .unwrap_or(trivia.len());
    let mut placed = if opens_list {
        trivia[..split].to_vec()
    } else {
        tokens::whitespace(arena, &format!("\n{indent}"))
            .unwrap_or_default()
            .to_vec()
    };
    if comments {
        placed.extend_from_slice(&trivia[split..]);
    }
    *slot = tokens::with_trivia(arena, slot, Some(arena.alloc_slice_copy(&placed)));
    if comments && !opens_list {
        // each added comment goes on its own line
        collapse_token(arena, slot);
    }
}

/// Moves a statement right below the one before it: the blank lines ahead of it, or of its first comment, go.
pub fn close_up<'a>(arena: &'a Arena, statement: &mut Node<'a>) {
    let indent = indentation(statement);
    let Some(slot) = leading_token_mut(statement) else {
        return;
    };
    let Some(trivia) = slot.free_floating else {
        return;
    };
    let split = trivia
        .iter()
        .position(|token| token.id != TokenId::T_WHITESPACE)
        .unwrap_or(trivia.len());
    let newlines: usize = trivia[..split]
        .iter()
        .map(|token| token.bytes().iter().filter(|byte| **byte == b'\n').count())
        .sum();
    if newlines < 2 {
        return;
    }
    let mut closed = tokens::whitespace(arena, &format!("\n{indent}"))
        .unwrap_or_default()
        .to_vec();
    closed.extend_from_slice(&trivia[split..]);
    *slot = tokens::with_trivia(arena, slot, Some(arena.alloc_slice_copy(&closed)));
}
