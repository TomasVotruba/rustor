//! Unwraps an `if` whose every branch, the `if`, each `elseif` and the `else`,
//! runs the same statements. The statements of the `if` branch take the place
//! of the whole statement, one indentation level up. An `if` condition with
//! side effects stays as a statement of its own, an `elseif` one keeps the
//! whole statement. Only brace-delimited blocks are touched,
//! and an `if` carrying comments outside its branches, or branches that differ
//! only in their comments, is left alone.

use std::collections::HashSet;

use php_parser::ast::{Arena, IntoNode, Node, StmtExpression, Vec as ArenaVec};
use php_parser::token::{Token, TokenId};
use php_parser::visitor::walk::for_each_child;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::{nodewalk, sideeffect, tokens};

/// Replaces an if/elseif/else whose branches all match with the branch body.
pub struct SimplifyIfElseWithSameContent;

impl Rule for SimplifyIfElseWithSameContent {
    fn name(&self) -> &'static str {
        "simplify-if-else-with-same-content"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["else"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            let statements = match node {
                Node::Root(n) => &mut n.stmts,
                Node::StmtStmtList(n) => &mut n.stmts,
                Node::StmtFunction(n) => &mut n.stmts,
                Node::ExprClosure(n) => &mut n.stmts,
                Node::StmtNamespace(n) => &mut n.stmts,
                Node::StmtCase(n) => &mut n.stmts,
                Node::StmtDefault(n) => &mut n.stmts,
                _ => return true,
            };
            if let Some(statements) = statements {
                changed |= unwrap(arena, statements);
            }
            true
        });
        changed
    }
}

/// Unwraps the matching ifs of the list, reporting whether any went.
fn unwrap<'a>(arena: &'a Arena, statements: &mut ArenaVec<'a, Node<'a>>) -> bool {
    let mut changed = false;
    let mut emptied = HashSet::new();
    let all = std::mem::replace(statements, ArenaVec::new_in(arena));
    for mut statement in all {
        let Some(body_is_empty) = shared_body(&statement) else {
            statements.push(statement);
            continue;
        };
        let keeps_condition = matches!(&statement, Node::StmtIf(if_node) if !sideeffect::pure(if_node.cond.as_ref()));
        if body_is_empty {
            if keeps_condition {
                if let Some(condition) = condition_statement(arena, &mut statement) {
                    statements.push(condition);
                    changed = true;
                    continue;
                }
                statements.push(statement);
                continue;
            }
            // dropped below, handing its leading whitespace on
            emptied.insert(address(&statement));
            statements.push(statement);
            changed = true;
            continue;
        }
        let Some((from, replacement, if_leading)) = dedent_plan(&statement) else {
            statements.push(statement);
            continue;
        };
        let condition = if keeps_condition {
            let Some(condition) = condition_statement(arena, &mut statement) else {
                statements.push(statement);
                continue;
            };
            Some(condition)
        } else {
            None
        };
        let Node::StmtIf(if_node) = &mut statement else {
            statements.push(statement);
            continue;
        };
        let Some(Node::StmtStmtList(body)) = if_node.stmt.as_mut() else {
            statements.push(statement);
            continue;
        };
        let mut body_statements = body.stmts.take().into_iter().flatten();
        if let Some(mut first) = body_statements.next() {
            dedent(arena, &mut first, &from, &replacement);
            match condition {
                Some(condition) => statements.push(condition),
                None => set_leading_whitespace(arena, &mut first, if_leading),
            }
            statements.push(first);
        }
        for mut rest in body_statements {
            dedent(arena, &mut rest, &from, &replacement);
            statements.push(rest);
        }
        changed = true;
    }
    if changed && !emptied.is_empty() {
        nodewalk::remove_statements(arena, statements, &mut |statement| {
            emptied.contains(&address(statement))
        });
    }
    changed
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

/// Whether the statements every branch of the if runs are none, or none when
/// the branches differ or the if cannot be unwrapped safely.
fn shared_body(statement: &Node<'_>) -> Option<bool> {
    let Node::StmtIf(if_node) = statement else {
        return None;
    };
    let Some(Node::StmtElse(else_node)) = &if_node.r#else else {
        return None;
    };
    if if_node.colon_tkn.is_some() || else_node.colon_tkn.is_some() {
        return None;
    }
    let Some(Node::StmtStmtList(body)) = &if_node.stmt else {
        return None;
    };
    let body_statements = body.stmts.as_deref().unwrap_or_default();
    if !unwrappable(body_statements) {
        return None;
    }

    let comments = statement_comments(body_statements);
    let signature = token_signature(body_statements);
    let mut branches = vec![else_node.stmt.as_ref()];
    for else_if in if_node.else_if.iter().flatten() {
        let Node::StmtElseIf(else_if) = else_if else {
            return None;
        };
        if else_if.colon_tkn.is_some() || !sideeffect::pure(else_if.cond.as_ref()) {
            return None;
        }
        branches.push(else_if.stmt.as_ref());
    }
    for branch in &branches {
        let Some(Node::StmtStmtList(branch_body)) = branch else {
            return None;
        };
        let branch_statements = branch_body.stmts.as_deref().unwrap_or_default();
        if token_signature(branch_statements) != signature || statement_comments(branch_statements) != comments {
            return None;
        }
    }

    // any comment outside the branch statements would be lost
    if nodewalk::comment_text(statement).len() != comments.len() * (branches.len() + 1) {
        return None;
    }
    Some(body_statements.is_empty())
}

/// Takes the condition out of the if as an expression statement in its place.
fn condition_statement<'a>(arena: &'a Arena, statement: &mut Node<'a>) -> Option<Node<'a>> {
    let leading = nodewalk::leading_token(statement).and_then(|token| token.free_floating);
    let Node::StmtIf(if_node) = statement else {
        return None;
    };
    let mut condition = if_node.cond.take()?;
    nodewalk::set_leading_trivia(arena, &mut condition, leading);
    Some(
        StmtExpression {
            expr: Some(condition),
            semi_colon_tkn: Some(tokens::char_token(arena, b';')),
            ..Default::default()
        }
        .node(arena),
    )
}

fn statement_comments(statements: &[Node<'_>]) -> String {
    statements.iter().map(nodewalk::comment_text).collect()
}

/// Whether the statements can move out of the branch: a declaration would
/// become unconditional and be hoisted.
fn unwrappable(statements: &[Node<'_>]) -> bool {
    !statements.iter().any(|statement| {
        matches!(
            statement,
            Node::StmtFunction(_)
                | Node::StmtClass(_)
                | Node::StmtInterface(_)
                | Node::StmtTrait(_)
                | Node::StmtEnum(_)
        )
    })
}

/// The line break with the branch indentation, its replacement at the
/// indentation of the if, and the whitespace leading the if, when the body sits
/// one level deeper than the if.
fn dedent_plan<'a>(statement: &Node<'a>) -> Option<(Vec<u8>, Vec<u8>, &'a Token<'a>)> {
    let Node::StmtIf(if_node) = statement else {
        return None;
    };
    let if_leading = leading_whitespace(nodewalk::leading_token(statement))?;
    let Some(Node::StmtStmtList(body)) = &if_node.stmt else {
        return None;
    };
    let first = body.stmts.as_deref().unwrap_or_default().first()?;
    let body_leading = leading_whitespace(nodewalk::leading_token(first))?;
    let outer = last_line_indent(if_leading.bytes())?;
    let inner = last_line_indent(body_leading.bytes())?;
    if inner.len() <= outer.len() || !inner.starts_with(outer) {
        return None;
    }
    let from = [b"\n".as_slice(), inner].concat();
    let replacement = [b"\n".as_slice(), outer].concat();
    Some((from, replacement, if_leading))
}

/// Moves a statement one indentation level up, in the whitespace and comments
/// hanging off its tokens.
fn dedent<'a>(arena: &'a Arena, statement: &mut Node<'a>, from: &[u8], replacement: &[u8]) {
    nodewalk::for_each_token_mut(statement, &mut |slot| {
        let Some(trivia) = slot.free_floating else {
            return;
        };
        let mut changed = false;
        let mut rewritten = Vec::with_capacity(trivia.len());
        for item in trivia {
            let dedentable =
                item.id == TokenId::T_WHITESPACE || item.id == TokenId::T_COMMENT || item.id == TokenId::T_DOC_COMMENT;
            let text = item.bytes();
            if dedentable && contains(text, from) {
                changed = true;
                let value: &'a [u8] = arena.alloc_slice_copy(&replace_all(text, from, replacement));
                rewritten.push(Token {
                    value: Some(value),
                    ..*item
                });
            } else {
                rewritten.push(*item);
            }
        }
        if changed {
            let trivia: &'a [Token<'a>] = arena.alloc_slice_copy(&rewritten);
            *slot = tokens::with_trivia(arena, slot, Some(trivia));
        }
    });
}

/// Puts the whitespace of the if in place of the whitespace opening the
/// statement's leading trivia.
fn set_leading_whitespace<'a>(arena: &'a Arena, statement: &mut Node<'a>, whitespace: &Token<'a>) {
    let Some(trivia) = nodewalk::leading_token(statement).and_then(|leading| leading.free_floating) else {
        return;
    };
    if trivia.first().is_none_or(|first| first.id != TokenId::T_WHITESPACE) {
        return;
    }
    let mut rewritten = trivia.to_vec();
    rewritten[0].value = whitespace.value;
    let rewritten: &'a [Token<'a>] = arena.alloc_slice_copy(&rewritten);
    nodewalk::set_leading_trivia(arena, statement, Some(rewritten));
}

fn leading_whitespace<'a>(leading: Option<&'a Token<'a>>) -> Option<&'a Token<'a>> {
    let first = leading?.free_floating?.first()?;
    (first.id == TokenId::T_WHITESPACE).then_some(first)
}

/// The spaces and tabs after the last line break of a whitespace token, or
/// none when it holds no line break.
fn last_line_indent(whitespace: &[u8]) -> Option<&[u8]> {
    let index = whitespace.iter().rposition(|&byte| byte == b'\n')?;
    Some(&whitespace[index + 1..])
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|window| window == needle)
}

fn replace_all(text: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let mut result = Vec::with_capacity(text.len());
    let mut index = 0;
    while index < text.len() {
        if text[index..].starts_with(from) {
            result.extend_from_slice(to);
            index += from.len();
        } else {
            result.push(text[index]);
            index += 1;
        }
    }
    result
}

/// Renders statements as their node kinds, nested as in the tree, and their
/// token values, so two runs compare equal when they differ only in whitespace
/// and comments.
fn token_signature(statements: &[Node<'_>]) -> Vec<u8> {
    let mut signature = Vec::new();
    for statement in statements {
        append_structure(statement, &mut signature);
        nodewalk::for_each_token(statement, &mut |token| {
            signature.push(0);
            signature.extend_from_slice(token.bytes());
        });
        signature.push(1);
    }
    signature
}

fn append_structure(node: &Node<'_>, signature: &mut Vec<u8>) {
    signature.push(b'<');
    signature.extend_from_slice(node.kind().as_bytes());
    for_each_child(node, &mut |child| append_structure(child, signature));
    signature.push(b'>');
}

#[cfg(test)]
mod tests {
    use super::SimplifyIfElseWithSameContent;
    use rustor_base::testing::assert_rule;

    fn assert(source: &str, expected: &str) {
        assert_rule(&SimplifyIfElseWithSameContent, source, expected);
    }

    #[test]
    fn unwraps_an_if_and_else_returning_the_same() {
        assert(
            r"<?php
function run($value)
{
    if ($value) {
        return 1;
    } else {
        return 1;
    }
}",
            r"<?php
function run($value)
{
    return 1;
}",
        );
    }

    #[test]
    fn unwraps_several_statements_with_elseif_branches() {
        assert(
            r"<?php
function run($value)
{
    echo 0;

    if ($value === 1) {
        echo 1;

        /** @var int $count */
        $count = 2;
    } elseif ($value === 2) {
        echo 1;

        /** @var int $count */
        $count = 2;
    } else {
        echo 1;

        /** @var int $count */
        $count = 2;
    }
}",
            r"<?php
function run($value)
{
    echo 0;

    echo 1;

    /** @var int $count */
    $count = 2;
}",
        );
    }

    #[test]
    fn moves_a_nested_block_up_a_level() {
        assert(
            r"<?php
class SomeClass
{
    public function run($items)
    {
        if ($items) {
            foreach ($items as $item) {
                echo $item;
            }
        } else {
            foreach ($items as $item) {
                echo $item;
            }
        }
    }
}",
            r"<?php
class SomeClass
{
    public function run($items)
    {
        foreach ($items as $item) {
            echo $item;
        }
    }
}",
        );
    }

    #[test]
    fn drops_an_if_whose_branches_are_all_empty() {
        assert(
            r"<?php
function run($value)
{
    if ($value) {
    } else {
    }
    echo 1;
}",
            r"<?php
function run($value)
{
    echo 1;
}",
        );
    }

    #[test]
    fn skips_different_content() {
        assert(
            r"<?php
if ($value) {
    return 1;
} else {
    return 2;
}",
            r"<?php
if ($value) {
    return 1;
} else {
    return 2;
}",
        );
    }

    #[test]
    fn skips_tokens_that_only_join_to_the_same_text() {
        assert(
            r"<?php
if ($value) {
    $a = + +$b;
} else {
    $a = ++$b;
}",
            r"<?php
if ($value) {
    $a = + +$b;
} else {
    $a = ++$b;
}",
        );
    }

    #[test]
    fn skips_a_missing_else() {
        assert(
            r"<?php
if ($value) {
    return 1;
} elseif ($other) {
    return 1;
}",
            r"<?php
if ($value) {
    return 1;
} elseif ($other) {
    return 1;
}",
        );
    }

    #[test]
    fn keeps_a_condition_with_side_effects() {
        assert(
            r"<?php
final class KeepConditionWithSideEffect
{
    private int $attempts = 0;

    public function methodCall()
    {
        if ($this->save()) {
            return true;
        } else {
            return true;
        }
    }

    public function increment()
    {
        if (++$this->attempts > 3) {
            return 'ok';
        } else {
            return 'ok';
        }
    }

    public function emptyBranches()
    {
        if ($this->save()) {
        } else {
        }
    }
}",
            r"<?php
final class KeepConditionWithSideEffect
{
    private int $attempts = 0;

    public function methodCall()
    {
        $this->save();
        return true;
    }

    public function increment()
    {
        ++$this->attempts > 3;
        return 'ok';
    }

    public function emptyBranches()
    {
        $this->save();
    }
}",
        );
    }

    #[test]
    fn keeps_a_condition_with_a_side_effect_in_a_callback() {
        assert(
            r"<?php
final class KeepCallbackCondition
{
    public function run(array $items)
    {
        if (array_filter($items, fn ($item) => $item->save()) !== []) {
            return 'ok';
        } else {
            return 'ok';
        }
    }
}",
            r"<?php
final class KeepCallbackCondition
{
    public function run(array $items)
    {
        array_filter($items, fn ($item) => $item->save()) !== [];
        return 'ok';
    }
}",
        );
    }

    #[test]
    fn drops_a_pure_condition() {
        assert(
            r"<?php
final class PureCondition
{
    public function run(string $name, int $count)
    {
        if (strlen($name) > 5 && $count === 1) {
            return 'ok';
        } else {
            return 'ok';
        }
    }
}",
            r"<?php
final class PureCondition
{
    public function run(string $name, int $count)
    {
        return 'ok';
    }
}",
        );
    }

    #[test]
    fn skips_an_elseif_condition_with_side_effects() {
        let source = r"<?php
final class SkipElseIfConditionWithSideEffect
{
    public function run(bool $isDraft)
    {
        if ($isDraft) {
            return 'ok';
        } elseif ($this->save()) {
            return 'ok';
        } else {
            return 'ok';
        }
    }
}";
        assert(source, source);
    }

    #[test]
    fn skips_a_comment_outside_the_branch_statements() {
        assert(
            r"<?php
// decide
if ($value) {
    return 1;
} else {
    return 1;
}",
            r"<?php
// decide
if ($value) {
    return 1;
} else {
    return 1;
}",
        );
    }

    #[test]
    fn skips_branches_differing_in_comments() {
        assert(
            r"<?php
if ($value) {
    // yes
    return 1;
} else {
    // no
    return 1;
}",
            r"<?php
if ($value) {
    // yes
    return 1;
} else {
    // no
    return 1;
}",
        );
    }

    #[test]
    fn skips_a_declaration_that_would_be_hoisted() {
        assert(
            r"<?php
if ($value) {
    function helper() {}
} else {
    function helper() {}
}",
            r"<?php
if ($value) {
    function helper() {}
} else {
    function helper() {}
}",
        );
    }
}
