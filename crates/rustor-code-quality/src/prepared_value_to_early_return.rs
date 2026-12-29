//! Returns straight from an if that only overrides a prepared default:
//! `$x = null; if (...) { $x = 1; } return $x;` becomes
//! `if (...) { return 1; } return null;`.
//!
//! Only a single if is rewritten: with several, the last matching if wins in
//! the original. Nothing between the default and the return may mention the
//! variable. A default that is not a constant now runs after the condition, so
//! the if must follow it and the condition must not be able to change it.

use std::collections::HashSet;

use php_parser::ast::{Arena, ExprAssign, IntoNode, Node, StmtExpression, StmtIf, StmtReturn, Vec};
use php_parser::token::TokenId;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nativefunction;
use rustor_base::rule::internal::nodewalk::{
    comment_text, inspect, leading_token, remove_statements, set_leading_trivia, token_comments,
};
use rustor_base::rule::internal::returnscope::{self, variable_name};
use rustor_base::rule::internal::sideeffect;
use rustor_base::rule::internal::tokens;
use rustor_base::rule::internal::variablescope::count_variable;

/// Returns early from an if that overrides a prepared value.
#[derive(Default)]
pub struct PreparedValueToEarlyReturn;

impl PreparedValueToEarlyReturn {
    pub fn new() -> Self {
        PreparedValueToEarlyReturn
    }
}

impl Rule for PreparedValueToEarlyReturn {
    fn name(&self) -> &'static str {
        "prepared-value-to-early-return"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        returnscope::rewrite(
            root,
            &mut |statements, unsafe_names| changed |= rewrite(arena, statements, unsafe_names),
            &blocks_dropped_default,
        );
        changed
    }
}

/// Blocks a body where the variable may be read without its default after a
/// throw (a try) or reached past it by a jump (a goto).
fn blocks_dropped_default(node: &Node<'_>) -> bool {
    matches!(node, Node::StmtTry(_) | Node::StmtGoto(_) | Node::StmtLabel(_))
}

fn rewrite<'a>(arena: &'a Arena, statements: &mut Vec<'a, Node<'a>>, unsafe_names: &HashSet<String>) -> bool {
    let mut changed = false;
    let mut index = 2;
    while index < statements.len() {
        if let Some(default_index) = match_at(statements, index, unsafe_names) {
            apply_at(arena, statements, index, default_index);
            changed = true;
            index -= 1;
        }
        index += 1;
    }
    changed
}

/// The index of the default assignment, when the return at index can be
/// rewritten.
fn match_at(statements: &[Node<'_>], index: usize, unsafe_names: &HashSet<String>) -> Option<usize> {
    let return_node = &statements[index];
    let Node::StmtReturn(return_statement) = return_node else {
        return None;
    };
    let name = variable_name(return_statement.expr.as_ref()?)?;
    if unsafe_names.contains(name) || comment_text(return_node) != token_comments(return_statement.return_tkn) {
        return None;
    }
    let Node::StmtIf(if_statement) = &statements[index - 1] else {
        return None;
    };
    if if_statement.colon_tkn.is_some()
        || if_statement
            .else_if
            .as_ref()
            .is_some_and(|else_ifs| !else_ifs.is_empty())
        || if_statement.r#else.is_some()
    {
        return None;
    }
    let (_, assign) = sole_assign(if_statement, name)?;
    if if_statement
        .cond
        .as_ref()
        .is_some_and(|cond| count_variable(cond, name) > 0)
        || assign.expr.as_ref().is_some_and(|expr| count_variable(expr, name) > 0)
    {
        return None;
    }
    let default_index = find_default(&statements[..index - 1], name)?;
    let Node::StmtExpression(default) = &statements[default_index] else {
        return None;
    };
    let value = assign_of(default, name)?.expr.as_ref()?;
    let movable = is_constant(value)
        || default_index + 2 == index && can_move_below(value, if_statement.cond.as_ref()?, unsafe_names);
    movable.then_some(default_index)
}

/// Rector's `canMoveBelowIf()`: whether a value reads the same after the condition ran, and can be left out when it
/// is true.
fn can_move_below(value: &Node<'_>, condition: &Node<'_>, unsafe_names: &HashSet<String>) -> bool {
    // a local variable can only be changed by a condition that names it, e.g. as a by-reference argument
    if let Some(name) = variable_name(value) {
        return !unsafe_names.contains(name) && count_variable(condition, name) == 0 && !holds_write(condition);
    }
    is_pure(value) && is_pure(condition)
}

fn holds_write(node: &Node<'_>) -> bool {
    let mut found = false;
    inspect(node, &mut |child| {
        found |= sideeffect::is_write(child);
        !found
    });
    found
}

/// Whether the expression runs no code of the project; an item of anything but a variable may be an `ArrayAccess`.
fn is_pure(node: &Node<'_>) -> bool {
    let mut reads_foreign_item = false;
    inspect(node, &mut |child| {
        if let Node::ExprArrayDimFetch(fetch) = child {
            reads_foreign_item |= !matches!(fetch.var, Some(Node::ExprVariable(_) | Node::ExprArrayDimFetch(_)));
        }
        !reads_foreign_item
    });
    !reads_foreign_item && sideeffect::pure_with(Some(node), &nativefunction::has_no_side_effects)
}

fn apply_at<'a>(arena: &'a Arena, statements: &mut Vec<'a, Node<'a>>, index: usize, default_index: usize) {
    if let Node::StmtIf(if_statement) = &mut statements[index - 1] {
        let slot = match &mut if_statement.stmt {
            Some(Node::StmtStmtList(list)) => list.stmts.as_mut().and_then(|stmts| stmts.first_mut()),
            other => other.as_mut(),
        };
        if let Some(slot) = slot
            && let Some(replacement) = return_of(arena, slot)
        {
            *slot = replacement;
        }
    }
    let default_value = match &mut statements[default_index] {
        Node::StmtExpression(statement) => match &mut statement.expr {
            Some(Node::ExprAssign(assign)) => assign.expr.take(),
            _ => None,
        },
        _ => None,
    };
    if let Node::StmtReturn(return_statement) = &mut statements[index]
        && let Some(mut value) = default_value
    {
        set_leading_trivia(arena, &mut value, tokens::whitespace(arena, " "));
        return_statement.expr = Some(value);
    }
    let mut position = 0;
    remove_statements(arena, statements, &mut |_| {
        position += 1;
        position - 1 == default_index
    });
}

/// The only statement of an if body, when it is a plain assignment of the
/// variable whose comments all survive the rewrite.
fn sole_assign<'t, 'a>(if_statement: &'t StmtIf<'a>, name: &str) -> Option<(&'t Node<'a>, &'t ExprAssign<'a>)> {
    let mut statement = if_statement.stmt.as_ref()?;
    if let Node::StmtStmtList(list) = statement {
        match list.stmts.as_deref() {
            Some([only]) => statement = only,
            _ => return None,
        }
    }
    let Node::StmtExpression(expression_statement) = statement else {
        return None;
    };
    let assign = assign_of(expression_statement, name)?;
    let value = assign.expr.as_ref()?;
    if !token_comments(leading_token(value)).is_empty() {
        return None;
    }
    if comment_text(statement) != token_comments(leading_token(statement)) + &comment_text(value) {
        return None;
    }
    Some((statement, assign))
}

/// Walks back from the if to the plain assignment that prepares the variable.
/// Every statement in between must leave the variable alone, and must not be
/// an if, which Rector would expect to be part of the chain.
fn find_default(statements: &[Node<'_>], name: &str) -> Option<usize> {
    for (index, statement) in statements.iter().enumerate().rev() {
        if let Node::StmtExpression(expression_statement) = statement
            && assign_of(expression_statement, name).is_some()
        {
            if !comment_text(statement).is_empty() {
                return None;
            }
            return Some(index);
        }
        if matches!(statement, Node::StmtIf(_)) || count_variable(statement, name) > 0 {
            return None;
        }
    }
    None
}

fn assign_of<'t, 'a>(statement: &'t StmtExpression<'a>, name: &str) -> Option<&'t ExprAssign<'a>> {
    let Some(Node::ExprAssign(assign)) = &statement.expr else {
        return None;
    };
    (variable_name(assign.var.as_ref()?)? == name).then_some(assign)
}

/// Whether an expression has the same value wherever it is evaluated: a
/// literal, a constant, or an array of those.
fn is_constant(expr: &Node<'_>) -> bool {
    match expr {
        Node::ScalarString(_) | Node::ScalarLnumber(_) | Node::ScalarDnumber(_) | Node::ExprConstFetch(_) => true,
        Node::ExprClassConstFetch(fetch) => matches!(fetch.class, Some(Node::Name(_) | Node::NameFullyQualified(_))),
        Node::ExprUnaryMinus(minus) => minus.expr.as_ref().is_some_and(is_constant),
        Node::ExprArray(array) => array.items.iter().flatten().all(|item| {
            let Node::ExprArrayItem(item) = item else {
                return true;
            };
            item.ampersand_tkn.is_none()
                && item.ellipsis_tkn.is_none()
                && item.key.as_ref().is_none_or(is_constant)
                && item.val.as_ref().is_none_or(is_constant)
        }),
        _ => false,
    }
}

/// `return <value>;` in place of the assignment statement, keeping its leading
/// trivia.
fn return_of<'a>(arena: &'a Arena, statement: &mut Node<'a>) -> Option<Node<'a>> {
    let trivia = leading_token(statement).and_then(|token| token.free_floating);
    let Node::StmtExpression(expression_statement) = statement else {
        return None;
    };
    let Some(Node::ExprAssign(assign)) = &mut expression_statement.expr else {
        return None;
    };
    let mut value = assign.expr.take()?;
    set_leading_trivia(arena, &mut value, tokens::whitespace(arena, " "));
    Some(
        StmtReturn {
            return_tkn: Some(tokens::with_trivia(
                arena,
                tokens::token(arena, TokenId::T_RETURN, "return"),
                trivia,
            )),
            expr: Some(value),
            semi_colon_tkn: Some(tokens::char_token(arena, b';')),
            ..Default::default()
        }
        .node(arena),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&PreparedValueToEarlyReturn::new(), source, expected);
    }

    #[test]
    fn returns_the_override_early_and_the_default_last() {
        check(
            "<?php
function run()
{
    $value = null;
    if (rand(0, 1)) {
        $value = 1 ;
    }
    return $value;
}",
            "<?php
function run()
{
    if (rand(0, 1)) {
        return 1;
    }
    return null;
}",
        );
    }

    #[test]
    fn keeps_an_unrelated_statement_in_between() {
        check(
            "<?php
class SomeClass
{
    public function run($items)
    {
        $value = [];
        echo 'a statement';
        if ($items) {
            $value = $items;
        }
        return $value;
    }
}",
            "<?php
class SomeClass
{
    public function run($items)
    {
        echo 'a statement';
        if ($items) {
            return $items;
        }
        return [];
    }
}",
        );
    }

    #[test]
    fn rewrites_an_if_without_braces() {
        check(
            "<?php\nfunction run($flag) {\n    $value = true;\n    if ($flag) $value = false;\n    return $value;\n}",
            "<?php\nfunction run($flag) {\n    if ($flag) return false;\n    return true;\n}",
        );
    }

    #[test]
    fn skips_several_ifs_as_the_last_one_wins() {
        let source = "<?php\nfunction run() {\n    $value = null;\n    if (rand(0, 1)) {\n        $value = 1;\n    }\n    if (rand(0, 2)) {\n        $value = 2;\n    }\n    return $value;\n}";
        check(source, source);
    }

    #[test]
    fn skips_a_default_that_is_not_a_constant() {
        let source = "<?php\nfunction run() {\n    $value = compute();\n    if (rand(0, 1)) {\n        $value = 1;\n    }\n    return $value;\n}";
        check(source, source);
    }

    #[test]
    fn returns_a_property_the_condition_cannot_change() {
        check(
            "<?php\nclass A {\n    function run($nick) {\n        $value = $this->name;\n        if ($nick !== null) {\n            $value = $nick;\n        }\n        return $value;\n    }\n}",
            "<?php\nclass A {\n    function run($nick) {\n        if ($nick !== null) {\n            return $nick;\n        }\n        return $this->name;\n    }\n}",
        );
    }

    #[test]
    fn returns_a_local_variable_after_a_call_in_the_condition() {
        check(
            "<?php\nfunction run($param) {\n    $value = $param;\n    if (enabled()) {\n        $value = 'on';\n    }\n    return $value;\n}",
            "<?php\nfunction run($param) {\n    if (enabled()) {\n        return 'on';\n    }\n    return $param;\n}",
        );
    }

    #[test]
    fn skips_a_value_the_condition_may_change() {
        for (value, condition) in [
            ("$param", "preg_match('#a#', 'a', $param)"),
            ("$param", "$other = load()"),
            ("$this->position", "$this->next()"),
            ("$this->items[0]", "$param"),
            ("$shared", "enabled()"),
        ] {
            let source = format!(
                "<?php\nclass A {{\n    function run($param, &$shared) {{\n        $value = {value};\n        if ({condition}) {{\n            $value = 'on';\n        }}\n        return $value;\n    }}\n}}"
            );
            check(&source, &source);
        }
    }

    #[test]
    fn skips_a_value_with_a_statement_before_the_if() {
        let source = "<?php\nfunction run($param, $flag) {\n    $value = $param;\n    $param = 'new';\n    if ($flag) {\n        $value = 'on';\n    }\n    return $value;\n}";
        check(source, source);
    }

    #[test]
    fn skips_a_variable_used_in_the_condition() {
        let source = "<?php\nfunction run() {\n    $value = 1;\n    if ($value === 1) {\n        $value = 0;\n    }\n    return $value;\n}";
        check(source, source);
    }

    #[test]
    fn skips_a_variable_changed_in_between() {
        let source = "<?php\nfunction run() {\n    $value = 'a';\n    $value .= 'b';\n    if (rand(0, 1)) {\n        $value = 'c';\n    }\n    return $value;\n}";
        check(source, source);
    }

    #[test]
    fn skips_an_if_with_an_else() {
        let source = "<?php\nfunction run() {\n    $value = null;\n    if (rand(0, 1)) {\n        $value = 1;\n    } else {\n        $value = 0;\n    }\n    return $value;\n}";
        check(source, source);
    }

    #[test]
    fn skips_a_body_with_try() {
        let source = "<?php\nfunction run() {\n    try {\n        $value = null;\n        if (rand(0, 1)) {\n            $value = load();\n        }\n        return $value;\n    } catch (Exception $exception) {\n        return $value;\n    }\n}";
        check(source, source);
    }

    #[test]
    fn skips_a_by_reference_parameter() {
        let source = "<?php\nfunction run(&$value) {\n    $value = null;\n    if (rand(0, 1)) {\n        $value = 1;\n    }\n    return $value;\n}";
        check(source, source);
    }

    #[test]
    fn skips_a_commented_default() {
        let source = "<?php\nfunction run() {\n    // fallback\n    $value = null;\n    if (rand(0, 1)) {\n        $value = 1;\n    }\n    return $value;\n}";
        check(source, source);
    }
}
