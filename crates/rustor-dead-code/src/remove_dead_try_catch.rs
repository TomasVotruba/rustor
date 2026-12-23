//! Drops a try/catch that changes nothing: one whose try block is empty, and
//! one whose every catch rethrows the caught exception as its first statement,
//! the try body then taking the place of the whole statement. Finally code, or
//! a comment the removal would lose, keeps the statement.

use php_parser::ast::{Arena, Node, StmtTry, Vec};
use php_parser::token::{Token, TokenId};
use php_parser::visitor::leading::leading_token_mut;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::{
    comment_text, for_each_token_mut, remove_statements, rewrite_statements, token_text,
};
use rustor_base::rule::internal::tokens;

/// Removes try/catch statements that only rethrow or guard nothing.
#[derive(Default)]
pub struct RemoveDeadTryCatch;

impl RemoveDeadTryCatch {
    pub fn new() -> Self {
        RemoveDeadTryCatch
    }
}

impl Rule for RemoveDeadTryCatch {
    fn name(&self) -> &'static str {
        "remove-dead-try-catch"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["try"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        rewrite_statements(root, &mut |statements| changed |= rewrite(arena, statements));
        changed
    }
}

/// Drops the empty try statements of a list and unwraps the rethrowing ones; whether it changed the list.
fn rewrite<'a>(arena: &'a Arena, statements: &mut Vec<'a, Node<'a>>) -> bool {
    let mut removed = false;
    remove_statements(arena, statements, &mut |statement| {
        let remove = matches!(statement, Node::StmtTry(try_statement)
            if is_removable(try_statement)
                && is_empty(try_statement.stmts.as_deref())
                && !has_comment(try_statement.try_tkn));
        removed |= remove;
        remove
    });

    if !statements.iter().any(is_unwrappable) {
        return removed;
    }
    let all = std::mem::replace(statements, Vec::new_in(arena));
    for statement in all {
        if !is_unwrappable(&statement) {
            statements.push(statement);
            continue;
        }
        if let Node::StmtTry(try_statement) = statement {
            statements.extend(unwrap(arena, try_statement));
        }
    }
    true
}

fn is_unwrappable(statement: &Node<'_>) -> bool {
    matches!(statement, Node::StmtTry(try_statement)
        if is_removable(try_statement)
            && is_rethrow_only(try_statement)
            // an empty body with a comment ahead of `try` has nothing to unwrap
            && try_statement.stmts.as_ref().is_some_and(|body| !body.is_empty()))
}

/// Whether the try statement has nothing that always runs or that would be
/// lost: no finally code and no comment in a catch or finally.
fn is_removable(try_statement: &StmtTry<'_>) -> bool {
    if let Some(finally) = &try_statement.finally
        && let Node::StmtFinally(finally_statement) = finally
        && (!is_empty(finally_statement.stmts.as_deref()) || !comment_text(finally).is_empty())
    {
        return false;
    }
    try_statement
        .catches
        .iter()
        .flatten()
        .all(|catch| comment_text(catch).is_empty())
}

fn is_empty(statements: Option<&[Node<'_>]>) -> bool {
    matches!(statements.unwrap_or_default(), [] | [Node::StmtNop(_)])
}

/// Whether every catch starts by throwing the exception it caught,
/// unchanged; one that handles it keeps the try, as the rethrows then keep
/// their exceptions from that catch.
fn is_rethrow_only(try_statement: &StmtTry<'_>) -> bool {
    let catches = try_statement.catches.as_deref().unwrap_or_default();
    if catches.is_empty() || has_comment(try_statement.close_curly_bracket_tkn) {
        return false;
    }
    catches.iter().all(rethrows_caught)
}

/// Whether the catch starts by throwing the exception it caught, unchanged.
fn rethrows_caught(catch: &Node<'_>) -> bool {
    let Node::StmtCatch(catch) = catch else {
        return false;
    };
    let Some(caught) = &catch.var else {
        return false;
    };
    let Some(first) = catch.stmts.as_ref().and_then(|statements| statements.first()) else {
        return false;
    };
    let thrown = match first {
        Node::StmtThrow(throw) => throw.expr.as_ref(),
        Node::StmtExpression(expression) => match &expression.expr {
            Some(Node::ExprThrow(throw)) => throw.expr.as_ref(),
            _ => return false,
        },
        _ => return false,
    };
    let Some(thrown @ Node::ExprVariable(_)) = thrown else {
        return false;
    };
    token_text(thrown) == token_text(caught)
}

/// The try body re-indented to the level of the try statement, the first
/// statement taking over the whitespace in front of `try`.
fn unwrap<'a>(arena: &'a Arena, try_statement: &mut StmtTry<'a>) -> Vec<'a, Node<'a>> {
    let mut body = try_statement.stmts.take().unwrap_or_else(|| Vec::new_in(arena));
    let try_leading = try_statement
        .try_tkn
        .and_then(|token| token.free_floating)
        .unwrap_or_default();
    let Some(first) = body.first_mut() else {
        return body;
    };
    let body_leading = leading_token_mut(first)
        .and_then(|token| token.free_floating)
        .unwrap_or_default();
    let outer_indent = last_line_indent(try_leading);
    let inner_indent = last_line_indent(body_leading);
    if inner_indent.starts_with(&outer_indent) && inner_indent.len() > outer_indent.len() {
        let from = [b"\n".as_slice(), &inner_indent].concat();
        let replacement = [b"\n".as_slice(), &outer_indent].concat();
        for statement in body.iter_mut() {
            dedent(arena, statement, &from, &replacement);
        }
    }

    let Some(first) = body.first_mut() else {
        return body;
    };
    if let Some(slot) = leading_token_mut(first) {
        // the first statement's own leading whitespace sat after `{`
        let mut own = slot.free_floating.unwrap_or_default();
        if own.first().is_some_and(|item| item.id == TokenId::T_WHITESPACE) {
            own = &own[1..];
        }
        let trivia: std::vec::Vec<Token<'a>> = try_leading.iter().chain(own).copied().collect();
        let trivia: tokens::Trivia<'a> = if trivia.is_empty() {
            None
        } else {
            Some(arena.alloc_slice_copy(&trivia))
        };
        *slot = tokens::with_trivia(arena, slot, trivia);
    }
    body
}

/// The whitespace after the last line break of the trivia, which is the
/// indentation the next token sits on.
fn last_line_indent(trivia: &[Token<'_>]) -> std::vec::Vec<u8> {
    let text: std::vec::Vec<u8> = trivia.iter().flat_map(|item| item.bytes().iter().copied()).collect();
    match text.iter().rposition(|&byte| byte == b'\n') {
        Some(index) if text[index + 1..].iter().all(|&byte| byte == b' ' || byte == b'\t') => {
            text[index + 1..].to_vec()
        }
        _ => std::vec::Vec::new(),
    }
}

/// Replaces the deeper indentation in the whitespace and comments of a
/// subtree; string literals keep their content.
fn dedent<'a>(arena: &'a Arena, node: &mut Node<'a>, from: &[u8], replacement: &[u8]) {
    for_each_token_mut(node, &mut |slot| {
        let Some(trivia) = slot.free_floating else {
            return;
        };
        if !trivia.iter().any(|item| contains(item.bytes(), from)) {
            return;
        }
        let rewritten: std::vec::Vec<Token<'a>> = trivia
            .iter()
            .map(|item| {
                if !contains(item.bytes(), from) {
                    return *item;
                }
                let value: &'a [u8] = arena.alloc_slice_copy(&replace_all(item.bytes(), from, replacement));
                Token {
                    value: Some(value),
                    ..*item
                }
            })
            .collect();
        let rewritten: &'a [Token<'a>] = arena.alloc_slice_copy(&rewritten);
        *slot = tokens::with_trivia(arena, slot, Some(rewritten));
    });
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|window| window == needle)
}

fn replace_all(text: &[u8], from: &[u8], replacement: &[u8]) -> std::vec::Vec<u8> {
    let mut result = std::vec::Vec::with_capacity(text.len());
    let mut index = 0;
    while index < text.len() {
        if text[index..].starts_with(from) {
            result.extend_from_slice(replacement);
            index += from.len();
        } else {
            result.push(text[index]);
            index += 1;
        }
    }
    result
}

fn has_comment(carrier: Option<&Token<'_>>) -> bool {
    carrier
        .and_then(|carrier| carrier.free_floating)
        .unwrap_or_default()
        .iter()
        .any(|item| item.id == TokenId::T_COMMENT || item.id == TokenId::T_DOC_COMMENT)
}

#[cfg(test)]
mod tests {
    use super::RemoveDeadTryCatch;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveDeadTryCatch::new(), source, expected);
    }

    #[test]
    fn drops_a_try_with_an_empty_body() {
        check(
            "<?php
function run()
{
    try {
        // some code
    } catch (Throwable $throwable) {
    } finally {
    }
    return 1;
}",
            "<?php
function run()
{
    return 1;
}",
        );
    }

    #[test]
    fn unwraps_a_try_whose_only_catch_rethrows() {
        check(
            "<?php
function run()
{
    // before
    try {
        $one = 1;
        if ($one > 1) {
            /**
             * doc
             */
            return 155;
        }
    } catch (Throwable $throwable) {
        throw $throwable;
    }
}",
            "<?php
function run()
{
    // before
    $one = 1;
    if ($one > 1) {
        /**
         * doc
         */
        return 155;
    }
}",
        );
    }

    #[test]
    fn keeps_a_try_whose_catch_throws_something_else() {
        let source = "<?php
function run($variable)
{
    try {
        doSomething();
    } catch (Throwable $throwable) {
        throw $variable;
    }
}";
        check(source, source);
    }

    #[test]
    fn keeps_a_try_with_finally_code() {
        let source = "<?php
function run()
{
    try {
    } catch (Throwable $throwable) {
        throw $throwable;
    } finally {
        reset();
    }
}";
        check(source, source);
    }

    #[test]
    fn keeps_a_try_with_an_empty_catch() {
        let source = "<?php
function run()
{
    try {
        call();
    } catch (Throwable $throwable) {
    }
}";
        check(source, source);
    }

    #[test]
    fn unwraps_a_try_whose_several_catches_all_rethrow() {
        check(
            "<?php
function run($name)
{
    try {
        if (!exists($name)) {
            throw new NotFoundException($name);
        }
        delete($name);
    } catch (NotFoundException $e) {
        throw $e;
    } catch (NotPermittedException $e) {
        throw $e;
    }
}",
            "<?php
function run($name)
{
    if (!exists($name)) {
        throw new NotFoundException($name);
    }
    delete($name);
}",
        );
    }

    #[test]
    fn keeps_a_try_whose_rethrow_guards_a_broader_catch() {
        let source = "<?php
function run()
{
    try {
        call();
    } catch (LogicException $exception) {
        throw $exception;
    } catch (Throwable $throwable) {
        report($throwable);
    }
}";
        check(source, source);
    }

    #[test]
    fn keeps_a_try_whose_catch_carries_a_comment() {
        let source = "<?php
function run()
{
    try {
        call();
    } catch (Throwable $throwable) {
        // rethrow on purpose
        throw $throwable;
    }
}";
        check(source, source);
    }
}
