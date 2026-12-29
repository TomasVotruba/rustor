//! Moves the comments of statements a rule folds into one above the new statement, each on its own line, as Rector's
//! CommentsMerger does.

use php_parser::ast::{Arena, Node};
use php_parser::token::{Token, TokenId};

use super::nodewalk::{comment_text, indentation, leading_token, set_leading_trivia, token_comments};
use super::tokens;

/// Whether every comment under the removed nodes leads one of the merged ones, both in print order, so none gets lost.
pub fn all_lead(removed: &[&Node<'_>], merged: &[&Node<'_>]) -> bool {
    let all: String = removed.iter().map(|node| comment_text(node)).collect();
    let leading: String = merged.iter().map(|node| token_comments(leading_token(node))).collect();
    all == leading
}

/// The comments ahead of the nodes, their lines moved from the indentation of the node to the given one.
pub fn leading<'a>(arena: &'a Arena, nodes: &[&Node<'a>], indent: &str) -> Vec<Token<'a>> {
    let mut comments = Vec::new();
    for node in nodes {
        let from = format!("\n{}", indentation(node));
        let to = format!("\n{indent}");
        for item in leading_token(node)
            .and_then(|token| token.free_floating)
            .unwrap_or_default()
        {
            if !is_comment(item) {
                continue;
            }
            // a line comment may carry its own line break
            let text = String::from_utf8_lossy(item.bytes());
            let text = text.trim_end_matches(['\r', '\n']).replace(&from, &to);
            let value: &'a [u8] = arena.alloc_slice_copy(text.as_bytes());
            comments.push(Token {
                value: Some(value),
                ..*item
            });
        }
    }
    comments
}

/// Puts the comments between the leading trivia of the statement and the statement.
pub fn append<'a>(arena: &'a Arena, statement: &mut Node<'a>, comments: &[Token<'a>]) {
    if comments.is_empty() {
        return;
    }
    let line_break = tokens::whitespace(arena, &format!("\n{}", indentation(statement))).unwrap_or_default();
    let mut trivia = leading_token(statement)
        .and_then(|token| token.free_floating)
        .unwrap_or_default()
        .to_vec();
    for comment in comments {
        trivia.push(*comment);
        trivia.extend_from_slice(line_break);
    }
    set_leading_trivia(arena, statement, Some(arena.alloc_slice_copy(&trivia)));
}

/// Puts the comments ahead of the statement and of its own comments.
pub fn prepend<'a>(arena: &'a Arena, statement: &mut Node<'a>, comments: &[Token<'a>]) {
    let line_break = tokens::whitespace(arena, &format!("\n{}", indentation(statement))).unwrap_or_default();
    let mut trivia = leading_token(statement)
        .and_then(|token| token.free_floating)
        .unwrap_or_default()
        .to_vec();
    let start = trivia.iter().position(is_comment).unwrap_or(trivia.len());
    let lines = comments
        .iter()
        .flat_map(|comment| std::iter::once(*comment).chain(line_break.iter().copied()));
    trivia.splice(start..start, lines);
    set_leading_trivia(arena, statement, Some(arena.alloc_slice_copy(&trivia)));
}

/// Drops the leading doc comments of the statement the predicate picks, each with the line break after it.
pub fn drop_docs<'a>(arena: &'a Arena, statement: &mut Node<'a>, is_dropped: &dyn Fn(&str) -> bool) {
    let trivia = leading_token(statement)
        .and_then(|token| token.free_floating)
        .unwrap_or_default();
    let mut kept = Vec::with_capacity(trivia.len());
    let mut after_dropped = false;
    for item in trivia {
        if item.id == TokenId::T_DOC_COMMENT && is_dropped(&String::from_utf8_lossy(item.bytes())) {
            after_dropped = true;
            continue;
        }
        if !(std::mem::take(&mut after_dropped) && item.id == TokenId::T_WHITESPACE) {
            kept.push(*item);
        }
    }
    if kept.len() != trivia.len() {
        set_leading_trivia(arena, statement, Some(arena.alloc_slice_copy(&kept)));
    }
}

fn is_comment(item: &Token<'_>) -> bool {
    item.id == TokenId::T_COMMENT || item.id == TokenId::T_DOC_COMMENT
}
