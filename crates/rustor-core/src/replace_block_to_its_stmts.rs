//! Unwraps a bare `{ ... }` block into the statement list around it, and drops
//! an empty one. A bare block opens no scope in PHP, so its braces only add a
//! level of indentation. A block whose braces carry a comment, or that
//! declares a function, class, interface, trait or enum, is left alone.

use std::collections::HashSet;

use php_parser::ast::{Arena, Node, StmtStmtList, Vec};
use php_parser::token::{Token, TokenId};
use php_parser::visitor::leading::leading_token_mut;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::{
    indentation, reindent, remove_statements, rewrite_statements, token_comments,
};
use rustor_base::rule::internal::tokens;

/// Replaces bare blocks with their statements.
pub struct ReplaceBlockToItsStmts;

impl Rule for ReplaceBlockToItsStmts {
    fn name(&self) -> &'static str {
        "replace-block-to-its-stmts"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        rewrite_statements(root, &mut |statements| {
            changed |= statements.iter().any(is_flattenable);
            let all = std::mem::replace(statements, Vec::new_in(arena));
            *statements = flatten(arena, all);
        });
        changed
    }
}

/// Identifies a node by its payload, which stays put while slots move.
fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

/// Replaces every bare block of a statement list with its statements,
/// recursively, and drops the empty ones.
fn flatten<'a>(arena: &'a Arena, statements: Vec<'a, Node<'a>>) -> Vec<'a, Node<'a>> {
    if !statements.iter().any(is_flattenable) {
        return statements;
    }
    let mut empty = HashSet::new();
    let mut kept = Vec::new_in(arena);
    for mut statement in statements {
        if !is_flattenable(&statement) {
            kept.push(statement);
            continue;
        }
        let outer_indent = indentation(&statement);
        let Node::StmtStmtList(block) = &mut statement else {
            kept.push(statement);
            continue;
        };
        let mut inner = flatten(arena, block.stmts.take().unwrap_or_else(|| Vec::new_in(arena)));
        if inner.is_empty() {
            empty.insert(address(&statement));
            kept.push(statement);
            continue;
        }
        unwrap(arena, block, &outer_indent, &mut inner);
        kept.extend(inner);
    }

    separate_emptied_namespace(arena, &mut kept, &empty);
    remove_statements(arena, &mut kept, &mut |statement| empty.contains(&address(statement)));
    kept
}

/// Mirrors how Rector prints a `namespace X;` left with no statement before
/// the closing tag: php-parser reprints the declaration, which ends in a line
/// break of its own, ahead of the gap before `?>`.
fn separate_emptied_namespace<'a>(arena: &'a Arena, statements: &mut [Node<'a>], removed: &HashSet<usize>) {
    for index in 0..statements.len() {
        let Node::StmtNamespace(namespace) = &statements[index] else {
            continue;
        };
        if namespace.semi_colon_tkn.is_none() {
            continue;
        }
        let mut next = index + 1;
        while next < statements.len() && removed.contains(&address(&statements[next])) {
            next += 1;
        }
        if next == index + 1 || next == statements.len() {
            continue;
        }
        let Node::StmtNop(closing) = &mut statements[next] else {
            continue;
        };
        let Some(semicolon) = closing.semi_colon_tkn else {
            continue;
        };
        if !semicolon.bytes().starts_with(b"?>") {
            continue;
        }
        // appended, as the removal hands the gap ahead of the emptied run to
        // the first whitespace of the closing tag
        let mut trivia: std::vec::Vec<Token<'a>> = semicolon.free_floating.unwrap_or_default().to_vec();
        trivia.extend_from_slice(tokens::whitespace(arena, "\n").unwrap_or_default());
        let trivia: &'a [Token<'a>] = arena.alloc_slice_copy(&trivia);
        closing.semi_colon_tkn = Some(tokens::with_trivia(arena, semicolon, Some(trivia)));
    }
}

/// Whether a statement is a bare block whose braces hold no comment and that
/// declares nothing which must stay at the top level.
fn is_flattenable(statement: &Node<'_>) -> bool {
    let Node::StmtStmtList(block) = statement else {
        return false;
    };
    let (Some(open), Some(close)) = (block.open_curly_bracket_tkn, block.close_curly_bracket_tkn) else {
        return false;
    };
    if !token_comments(Some(open)).is_empty() || !token_comments(Some(close)).is_empty() {
        return false;
    }
    !block.stmts.iter().flatten().any(is_declaration)
}

fn is_declaration(statement: &Node<'_>) -> bool {
    matches!(
        statement,
        Node::StmtFunction(_) | Node::StmtClass(_) | Node::StmtInterface(_) | Node::StmtTrait(_) | Node::StmtEnum(_)
    )
}

/// Moves the block's statements out one level: they lose the block's extra
/// indentation and the first one takes over the whitespace before `{`.
fn unwrap<'a>(arena: &'a Arena, block: &StmtStmtList<'a>, outer_indent: &str, statements: &mut [Node<'a>]) {
    let Some(first) = statements.first() else {
        return;
    };
    let inner_indent = indentation(first);
    for statement in statements.iter_mut() {
        reindent(arena, statement, &inner_indent, outer_indent);
    }
    let Some(first) = statements.first_mut().and_then(leading_token_mut) else {
        return;
    };
    let mut rest = first.free_floating.unwrap_or_default();
    if rest.first().is_some_and(|trivia| trivia.id == TokenId::T_WHITESPACE) {
        rest = &rest[1..];
    }
    let open = block.open_curly_bracket_tkn.and_then(|open| open.free_floating);
    let mut trivia: std::vec::Vec<Token<'a>> = open.unwrap_or_default().to_vec();
    trivia.extend_from_slice(rest);
    let trivia: &'a [Token<'a>] = arena.alloc_slice_copy(&trivia);
    *first = tokens::with_trivia(arena, first, Some(trivia));
}

#[cfg(test)]
mod tests {
    use super::ReplaceBlockToItsStmts;
    use rustor_base::testing::assert_rule;

    #[test]
    fn keeps_a_line_break_for_the_namespace_an_empty_block_leaves_bare_before_the_closing_tag() {
        assert_rule(
            &ReplaceBlockToItsStmts,
            "<?php\n\nnamespace App;\n\n{\n}\n\n?>\n",
            "<?php\n\nnamespace App;\n\n\n?>\n",
        );
    }

    #[test]
    fn unwraps_a_bare_block_in_a_function_body() {
        assert_rule(
            &ReplaceBlockToItsStmts,
            "<?php
function run()
{
    $a = 1;
    {
        $b = 2;
        $c = 3;
    }
    return $a;
}",
            "<?php
function run()
{
    $a = 1;
    $b = 2;
    $c = 3;
    return $a;
}",
        );
    }

    #[test]
    fn unwraps_nested_blocks() {
        assert_rule(
            &ReplaceBlockToItsStmts,
            "<?php
function run()
{
    {
        {
            $b = 2;
        }
    }
}",
            "<?php
function run()
{
    $b = 2;
}",
        );
    }

    #[test]
    fn keeps_a_comment_after_the_brace_and_a_block_declaring_a_function() {
        assert_rule(
            &ReplaceBlockToItsStmts,
            "<?php
function run()
{
    { // keep
        $b = 2;
    }
    {
        function inner() {}
    }
}",
            "<?php
function run()
{
    // keep
    $b = 2;
    {
        function inner() {}
    }
}",
        );
    }

    #[test]
    fn keeps_block_bodies_of_control_structures() {
        let source = "<?php
if ($value) {
    $b = 2;
}";
        assert_rule(&ReplaceBlockToItsStmts, source, source);
    }
}
