//! Drops the blank lines between statements, the way php-parser lays out
//! statements it prints afresh.

use php_parser::ast::{Arena, Node};
use php_parser::token::{Token, TokenId};
use php_parser::visitor::leading::leading_token_mut;

use super::nodewalk::inspect_mut;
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

/// Drops the blank lines ahead of one statement.
pub fn collapse_before<'a>(arena: &'a Arena, statement: &mut Node<'a>) {
    if let Some(slot) = leading_token_mut(statement) {
        collapse_token(arena, slot);
    }
}
