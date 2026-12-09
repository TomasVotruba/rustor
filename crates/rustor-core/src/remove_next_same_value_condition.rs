//! Merges two adjacent `if` statements with the same condition into one.
//! Both must be plain braced ifs without `elseif`/`else`, the condition must
//! be free of side effects, and the first body must not be able to change it.

use php_parser::ast::{Arena, IntoNode, Node, StmtIf, StmtNop, StmtStmtList, Vec};
use php_parser::token::{Token, TokenId};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{
    comment_text, indentation, inspect, leading_token, reindent, rewrite_statements, set_leading_trivia,
    token_comments, token_text,
};
use rustor_base::rule::internal::sideeffect;
use rustor_base::rule::internal::tokens;
use rustor_base::rule::internal::variablescope::{count_variable, has_hidden_access};

/// Merges an if into the previous one with the same condition.
#[derive(Default)]
pub struct RemoveNextSameValueCondition;

impl RemoveNextSameValueCondition {
    pub fn new() -> Self {
        RemoveNextSameValueCondition
    }
}

impl Rule for RemoveNextSameValueCondition {
    fn name(&self) -> &'static str {
        "remove-next-same-value-condition"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        rewrite_statements(root, &mut |statements| {
            let mut index = 0;
            while index < statements.len() {
                while index + 1 < statements.len() && can_merge(&statements[index], &statements[index + 1]) {
                    let next = statements.remove(index + 1);
                    changed = true;
                    if let Node::StmtIf(if_node) = &mut statements[index] {
                        merge(arena, if_node, next);
                    }
                }
                index += 1;
            }
        });
        changed
    }
}

/// Whether the next if's body and leading comments can move into the first.
fn can_merge(statement: &Node<'_>, next: &Node<'_>) -> bool {
    let (Node::StmtIf(if_node), Node::StmtIf(next_if)) = (statement, next) else {
        return false;
    };
    let Some((body_node, body)) = plain_body(if_node) else {
        return false;
    };
    let Some((_, next_body)) = plain_body(next_if) else {
        return false;
    };
    let Some(condition) = &if_node.cond else {
        return false;
    };
    if Some(token_text(condition)) != next_if.cond.as_ref().map(token_text) || !sideeffect::pure(Some(condition)) {
        return false;
    }
    if !condition_stable(condition, body_node) {
        return false;
    }
    // the comments above the next if need an indented first statement to stay with
    if has_comment(next_if.if_tkn)
        && !next_body
            .stmts
            .as_ref()
            .and_then(|stmts| stmts.first())
            .is_some_and(|first| !indentation(first).is_empty())
    {
        return false;
    }
    // comments other than the leading ones or inside the moved statements would be lost
    !(has_comment(body.close_curly_bracket_tkn)
        || next_if.cond.as_ref().is_some_and(|cond| !comment_text(cond).is_empty())
        || has_comment(next_if.open_parenthesis_tkn)
        || has_comment(next_if.close_parenthesis_tkn)
        || has_comment(next_body.open_curly_bracket_tkn)
        || has_comment(next_body.close_curly_bracket_tkn))
}

/// Moves the next if's body and leading comments into the first if.
fn merge<'a>(arena: &'a Arena, if_node: &mut StmtIf<'a>, next: Node<'a>) {
    let outer_indent = indentation(&next);
    let Node::StmtIf(next_if) = next else {
        return;
    };
    let mut moved = match &mut next_if.stmt {
        Some(Node::StmtStmtList(next_body)) => next_body.stmts.take(),
        _ => None,
    };
    if has_comment(next_if.if_tkn)
        && let Some(first) = moved.as_mut().and_then(|stmts| stmts.first_mut())
    {
        let comments = next_if.if_tkn.and_then(|token| token.free_floating).unwrap_or_default();
        move_comments_into_body(arena, comments, first, &outer_indent);
    }
    if let Some(Node::StmtStmtList(body)) = &mut if_node.stmt
        && let Some(moved) = moved
    {
        body.stmts.get_or_insert_with(|| Vec::new_in(arena)).extend(moved);
    }
}

/// Puts the comments above the next if ahead of its first statement, after a
/// blank line, so they keep describing that code once the body joins the
/// previous if.
fn move_comments_into_body<'a>(arena: &'a Arena, comments: &'a [Token<'a>], first: &mut Node<'a>, outer_indent: &str) {
    let inner_indent = indentation(first);
    let mut comments = comments;
    if comments.first().is_some_and(|token| token.id == TokenId::T_WHITESPACE) {
        comments = &comments[1..];
    }
    let carrier = tokens::with_trivia(arena, tokens::char_token(arena, b';'), Some(comments));
    let mut holder = StmtNop {
        semi_colon_tkn: Some(carrier),
        ..Default::default()
    }
    .node(arena);
    reindent(arena, &mut holder, outer_indent, &inner_indent);
    let comments = leading_token(&holder)
        .and_then(|token| token.free_floating)
        .unwrap_or_default();

    let mut own_trivia = leading_token(first)
        .and_then(|token| token.free_floating)
        .unwrap_or_default();
    // the whitespace before the next if already ends with the indentation
    if comments.last().is_some_and(|token| token.id == TokenId::T_WHITESPACE)
        && own_trivia
            .first()
            .is_some_and(|token| token.id == TokenId::T_WHITESPACE)
    {
        own_trivia = &own_trivia[1..];
    }

    let blank_line = tokens::whitespace(arena, &format!("\n\n{inner_indent}")).unwrap_or_default();
    let trivia: std::vec::Vec<Token<'a>> = blank_line.iter().chain(comments).chain(own_trivia).copied().collect();
    let trivia: &'a [Token<'a>] = arena.alloc_slice_copy(&trivia);
    set_leading_trivia(arena, first, Some(trivia));
}

/// The braced body of an if without elseif or else.
fn plain_body<'t, 'a>(if_node: &'t StmtIf<'a>) -> Option<(&'t Node<'a>, &'t StmtStmtList<'a>)> {
    if if_node.colon_tkn.is_some()
        || if_node.else_if.as_ref().is_some_and(|else_ifs| !else_ifs.is_empty())
        || if_node.r#else.is_some()
    {
        return None;
    }
    match &if_node.stmt {
        Some(node @ Node::StmtStmtList(body)) => Some((node, body)),
        _ => None,
    }
}

/// Whether running the body cannot change the condition's value.
fn condition_stable(condition: &Node<'_>, body: &Node<'_>) -> bool {
    if has_hidden_access(body) {
        return false;
    }
    let mut reads_property = false;
    let mut stable = true;
    inspect(condition, &mut |node| {
        match node {
            Node::ExprVariable(variable) => match identifier_name(variable.name.as_ref()) {
                Some(name) if count_variable(body, name) == 0 => {}
                _ => stable = false,
            },
            Node::ExprPropertyFetch(_)
            | Node::ExprStaticPropertyFetch(_)
            | Node::ExprConstFetch(_)
            | Node::ExprClassConstFetch(_) => reads_property = true,
            _ => {}
        }
        stable
    });
    stable && (!reads_property || !has_call(body))
}

/// Whether a subtree runs code it does not show: a call, an instantiation or
/// anything that may reach a magic method.
fn has_call(node: &Node<'_>) -> bool {
    let mut found = false;
    inspect(node, &mut |child| {
        if matches!(
            child,
            Node::ExprFunctionCall(_)
                | Node::ExprMethodCall(_)
                | Node::ExprNullsafeMethodCall(_)
                | Node::ExprStaticCall(_)
                | Node::ExprNew(_)
                | Node::ExprPropertyFetch(_)
                | Node::ExprNullsafePropertyFetch(_)
                | Node::ExprStaticPropertyFetch(_)
                | Node::StmtUnset(_)
                | Node::ExprAssignReference(_)
        ) {
            found = true;
        }
        !found
    });
    found
}

fn has_comment(carrier: Option<&Token<'_>>) -> bool {
    !token_comments(carrier).is_empty()
}

#[cfg(test)]
mod tests {
    use super::RemoveNextSameValueCondition;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveNextSameValueCondition::new(), source, expected);
    }

    #[test]
    fn merges_the_next_if_with_the_same_condition() {
        check(
            "<?php
function run(array $items)
{
    $count = 100;
    if ($items === []) {
        $count = 0;
    }

    if ($items === []) {
        return $count;
    }
}",
            "<?php
function run(array $items)
{
    $count = 100;
    if ($items === []) {
        $count = 0;
        return $count;
    }
}",
        );
    }

    #[test]
    fn moves_the_comment_of_the_next_if_into_the_body_and_merges_a_chain_of_three() {
        check(
            "<?php
function run(array $items)
{
    // 1
    if ($items === []) {
        echo 1;
    }
    // 2
    if ($items === []) {
        echo 2;
    }
    if ($items === []) {
        echo 3;
    }
}",
            "<?php
function run(array $items)
{
    // 1
    if ($items === []) {
        echo 1;

        // 2
        echo 2;
        echo 3;
    }
}",
        );
    }

    #[test]
    fn keeps_the_comment_of_the_next_if_above_the_code_it_describes() {
        check(
            "<?php
function save(bool $isNew, array $records)
{
    if (!$isNew) {
        // Drop any site settings that are no longer being used
        foreach ($records as $record) {
            $record->delete();
        }
    }

    // Finally, deal with the existing categories...
    // -----------------------------------------------------------------

    if (!$isNew) {
        // Get all of the category IDs in this group
        $categoryIds = [];
    }
}",
            "<?php
function save(bool $isNew, array $records)
{
    if (!$isNew) {
        // Drop any site settings that are no longer being used
        foreach ($records as $record) {
            $record->delete();
        }

        // Finally, deal with the existing categories...
        // -----------------------------------------------------------------

        // Get all of the category IDs in this group
        $categoryIds = [];
    }
}",
        );
    }

    #[test]
    fn keeps_the_next_if_when_its_comment_has_no_statement_to_stay_with() {
        let source = "<?php
function run(array $items)
{
    if ($items === []) {
        echo 1;
    }

    // nothing to do yet
    if ($items === []) {
    }
}";
        check(source, source);
    }

    #[test]
    fn keeps_ifs_when_the_first_body_may_change_the_condition() {
        let source = "<?php
function run(array $items)
{
    if ($items === []) {
        $items = ['a'];
    }
    if ($items === []) {
        return 1;
    }
    if ($this->items === []) {
        $this->load();
    }
    if ($this->items === []) {
        return 2;
    }
    if (count($list) === 0) {
        extract($data);
    }
    if (count($list) === 0) {
        return 3;
    }
}";
        check(source, source);
    }

    #[test]
    fn keeps_ifs_with_an_else_a_call_in_the_condition_or_statements_between() {
        let source = "<?php
function run(array $items)
{
    if ($items === []) {
        echo 1;
    }
    if ($items === []) {
        echo 2;
    } else {
        echo 3;
    }
    if (check($items)) {
        echo 1;
    }
    if (check($items)) {
        echo 2;
    }
    if ($items) {
        echo 1;
    }
    echo 0;
    if ($items) {
        echo 2;
    }
}";
        check(source, source);
    }
}
