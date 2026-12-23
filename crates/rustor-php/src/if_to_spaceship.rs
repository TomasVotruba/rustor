//! Folds a comparator written as `if ($a == $b) { return 0; } return $a < $b ? -1 : 1;` - with or
//! without the else - into `return $a <=> $b;`, the spaceship operator PHP 7.0 added. The operands
//! must be pure, since the spaceship evaluates them once. A `===` guard folds too. Rector reprints
//! a closure whose guard it drops, so its header reads `function (`.

use php_parser::ast::{Arena, IntoNode, Node, StmtIf, StmtReturn, Vec};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::{self, comment_text, token_comments};
use rustor_base::rule::internal::{spaceship, tokens};

/// Replaces an equality guard and a -1/1 ternary return with `<=>`.
#[derive(Default)]
pub struct IfToSpaceship {
    php_version: Option<Version>,
}

impl IfToSpaceship {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_version(php_version: Version) -> Self {
        IfToSpaceship {
            php_version: Some(php_version),
        }
    }
}

impl Rule for IfToSpaceship {
    fn name(&self) -> &'static str {
        "if-to-spaceship"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            let Node::ExprClosure(closure) = node else {
                return true;
            };
            let Some(statements) = closure.stmts.as_mut() else {
                return true;
            };
            let count = statements.len();
            changed |= fold(arena, statements);
            if statements.len() < count
                && closure.ampersand_tkn.is_none()
                && let Some(open) = closure.open_parenthesis_tkn
            {
                closure.open_parenthesis_tkn = Some(tokens::with_trivia(arena, open, tokens::whitespace(arena, " ")));
            }
            true
        });
        nodewalk::rewrite_statements(root, &mut |statements| changed |= fold(arena, statements));
        changed
    }
}

/// Replaces an if/else comparator with its return, and an if followed by a
/// ternary return with that return.
/// Folds the comparators of the statements, telling whether any was folded.
fn fold<'a>(arena: &'a Arena, statements: &mut Vec<'a, Node<'a>>) -> bool {
    let all = std::mem::replace(statements, Vec::new_in(arena));
    let mut remaining = all.into_iter().peekable();
    let mut changed = false;
    while let Some(statement) = remaining.next() {
        if let Some(ascending) = if_else_plan(&statement) {
            statements.push(fold_if_else(arena, statement, ascending));
            changed = true;
            continue;
        }
        if let Some(next) = remaining.peek_mut()
            && let Some(ascending) = if_return_plan(&statement, next)
        {
            fold_if_return(arena, statement, next, ascending);
            statements.extend(remaining.next());
            changed = true;
            continue;
        }
        statements.push(statement);
    }
    changed
}

/// Matches `if ($a == $b) { return 0; } else { return <ternary>; }`.
fn if_else_plan(statement: &Node<'_>) -> Option<bool> {
    let (if_stmt, first, second) = equality_guard(statement)?;
    let Some(Node::StmtElse(else_stmt)) = if_stmt.r#else.as_ref() else {
        return None;
    };
    if else_stmt.colon_tkn.is_some() {
        return None;
    }
    let ternary_return = only_return(else_stmt.stmt.as_ref()?)?;
    let ascending = spaceship_for(ternary_return.expr.as_ref()?, first, second)?;
    if has_inner_comment(statement, if_stmt.if_tkn) {
        return None;
    }
    Some(ascending)
}

fn fold_if_else<'a>(arena: &'a Arena, statement: Node<'a>, ascending: bool) -> Node<'a> {
    let Node::StmtIf(if_stmt) = statement else {
        return statement;
    };
    let trivia = if_stmt.if_tkn.and_then(|token| token.free_floating);
    let Some((first, second)) = take_guard_operands(if_stmt) else {
        return Node::StmtIf(if_stmt);
    };
    let folded = if ascending {
        spaceship::new(arena, first, second)
    } else {
        spaceship::new(arena, second, first)
    };
    let return_tkn = tokens::token(arena, TokenId::T_RETURN, "return");
    StmtReturn {
        return_tkn: Some(tokens::with_trivia(arena, return_tkn, trivia)),
        expr: Some(folded),
        semi_colon_tkn: Some(tokens::char_token(arena, b';')),
        ..Default::default()
    }
    .node(arena)
}

/// Matches `if ($a == $b) { return 0; }` followed by `return <ternary>;`.
fn if_return_plan(statement: &Node<'_>, next: &Node<'_>) -> Option<bool> {
    let (if_stmt, first, second) = equality_guard(statement)?;
    if if_stmt.r#else.is_some() {
        return None;
    }
    let Node::StmtReturn(ternary_return) = next else {
        return None;
    };
    let return_tkn = ternary_return.return_tkn?;
    if has_inner_comment(statement, if_stmt.if_tkn) || has_inner_comment(next, Some(return_tkn)) {
        return None;
    }
    if !token_comments(Some(return_tkn)).is_empty() {
        return None;
    }
    spaceship_for(ternary_return.expr.as_ref()?, first, second)
}

/// Rewrites the return in place; the guard is dropped.
fn fold_if_return<'a>(arena: &'a Arena, statement: Node<'a>, next: &mut Node<'a>, ascending: bool) {
    let Node::StmtIf(if_stmt) = statement else {
        return;
    };
    let Node::StmtReturn(ternary_return) = next else {
        return;
    };
    let trivia = if_stmt.if_tkn.and_then(|token| token.free_floating);
    let Some((first, second)) = take_guard_operands(if_stmt) else {
        return;
    };
    ternary_return.expr = Some(if ascending {
        spaceship::new(arena, first, second)
    } else {
        spaceship::new(arena, second, first)
    });
    if let Some(return_tkn) = ternary_return.return_tkn {
        ternary_return.return_tkn = Some(tokens::with_trivia(arena, return_tkn, trivia));
    }
}

/// Matches `if ($a == $b) { return 0; }` (or `===`), braced or not, with no
/// elseif, giving the compared operands.
fn equality_guard<'t, 'a>(statement: &'t Node<'a>) -> Option<(&'t StmtIf<'a>, &'t Node<'a>, &'t Node<'a>)> {
    let Node::StmtIf(if_stmt) = statement else {
        return None;
    };
    if if_stmt.if_tkn.is_none()
        || if_stmt.colon_tkn.is_some()
        || if_stmt.else_if.as_ref().is_some_and(|list| !list.is_empty())
    {
        return None;
    }
    let (first, second) = guard_operands(if_stmt)?;
    let zero_return = only_return(if_stmt.stmt.as_ref()?)?;
    if spaceship::int_value(zero_return.expr.as_ref()?) != Some(0) {
        return None;
    }
    Some((if_stmt, first, second))
}

fn guard_operands<'t, 'a>(if_stmt: &'t StmtIf<'a>) -> Option<(&'t Node<'a>, &'t Node<'a>)> {
    match spaceship::unwrap(if_stmt.cond.as_ref()?) {
        Node::ExprBinaryEqual(comparison) => Some((comparison.left.as_ref()?, comparison.right.as_ref()?)),
        Node::ExprBinaryIdentical(comparison) => Some((comparison.left.as_ref()?, comparison.right.as_ref()?)),
        _ => None,
    }
}

fn take_guard_operands<'a>(if_stmt: &mut StmtIf<'a>) -> Option<(Node<'a>, Node<'a>)> {
    match spaceship::unwrap_owned(if_stmt.cond.take()?) {
        Node::ExprBinaryEqual(comparison) => Some((comparison.left.take()?, comparison.right.take()?)),
        Node::ExprBinaryIdentical(comparison) => Some((comparison.left.take()?, comparison.right.take()?)),
        _ => None,
    }
}

/// Whether the `<=>` a `<`/`>` ternary yielding 1 and -1 stands for is
/// `first <=> second`, given the operands the guard compared for equality.
fn spaceship_for(expr: &Node<'_>, first: &Node<'_>, second: &Node<'_>) -> Option<bool> {
    let Node::ExprTernary(ternary) = spaceship::unwrap(expr) else {
        return None;
    };
    ternary.if_true.as_ref()?;
    let (left, right, smaller) = spaceship::comparison(ternary.cond.as_ref()?)?;
    let if_true = ternary.if_true.as_ref().and_then(spaceship::int_value)?;
    let if_false = ternary.if_false.as_ref().and_then(spaceship::int_value)?;
    if if_true * if_false != -1 {
        return None;
    }
    if spaceship::same(left, first) && spaceship::same(right, second) {
        Some(smaller == (if_true == -1))
    } else if spaceship::same(left, second) && spaceship::same(right, first) {
        Some(smaller == (if_true == 1))
    } else {
        None
    }
}

/// The single return with a value a body consists of, braced or not.
fn only_return<'t, 'a>(mut body: &'t Node<'a>) -> Option<&'t StmtReturn<'a>> {
    if let Node::StmtStmtList(list) = body {
        match list.stmts.as_deref() {
            Some([single]) => body = single,
            _ => return None,
        }
    }
    let Node::StmtReturn(return_stmt) = body else {
        return None;
    };
    return_stmt.expr.as_ref()?;
    Some(return_stmt)
}

/// Whether a node carries a comment anywhere but ahead of its first token.
fn has_inner_comment(node: &Node<'_>, leading: Option<&php_parser::token::Token<'_>>) -> bool {
    comment_text(node) != token_comments(leading)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn assert_folds(source: &str, expected: &str) {
        assert_rule(&IfToSpaceship::new(), source, expected);
    }

    #[test]
    fn folds_an_if_followed_by_a_ternary_return() {
        assert_folds(
            "<?php function compare($a, $b) {
    if ($a[0] == $b[0]) {
        return 0;
    }

    return ($a[0] < $b[0]) ? 1 : -1;
}",
            "<?php function compare($a, $b) {
    return $b[0] <=> $a[0];
}",
        );
    }

    #[test]
    fn writes_the_header_of_a_closure_it_drops_a_guard_from_as_rector_reprints_it() {
        assert_folds(
            "<?php usort($items, function($a, $b) {
    if ($a == $b) {
        return 0;
    }
    return $a > $b ? -1 : 1;
});",
            "<?php usort($items, function ($a, $b) {
    return $b <=> $a;
});",
        );
    }

    #[test]
    fn keeps_the_header_of_a_closure_whose_if_else_it_folds() {
        assert_folds(
            "<?php usort($items, function($a, $b) {
    if ($a == $b) {
        return 0;
    } else {
        return $a > $b ? -1 : 1;
    }
});",
            "<?php usort($items, function($a, $b) {
    return $b <=> $a;
});",
        );
    }

    #[test]
    fn folds_an_if_else_comparator() {
        assert_folds(
            "<?php function compare($a, $b) {
    if ($a == $b) {
        return 0;
    } else {
        return ($a < $b) ? -1 : 1;
    }
}",
            "<?php function compare($a, $b) {
    return $a <=> $b;
}",
        );
    }

    #[test]
    fn folds_a_greater_ternary() {
        assert_folds(
            "<?php function compare($a, $b) {
    if ($a == $b) {
        return 0;
    }
    return $a > $b ? -1 : 1;
}",
            "<?php function compare($a, $b) {
    return $b <=> $a;
}",
        );
    }

    #[test]
    fn folds_flipped_ternary_operands() {
        assert_folds(
            "<?php function compare($a, $b) {
    if ($a == $b) {
        return 0;
    }
    return $b < $a ? 1 : -1;
}",
            "<?php function compare($a, $b) {
    return $a <=> $b;
}",
        );
    }

    #[test]
    fn folds_pure_count_calls() {
        assert_folds(
            "<?php function compare($a, $b) {
    if (count($a) === count($b)) {
        return 0;
    }
    return count($a) > count($b) ? -1 : 1;
}",
            "<?php function compare($a, $b) {
    return count($b) <=> count($a);
}",
        );
    }

    #[test]
    fn keeps_the_comment_above_the_if() {
        assert_folds(
            "<?php function compare($a, $b) {
    // order
    if ($a == $b) {
        return 0;
    }
    return $a < $b ? -1 : 1;
}",
            "<?php function compare($a, $b) {
    // order
    return $a <=> $b;
}",
        );
    }

    #[test]
    fn folds_an_identical_guard_on_int_casts() {
        assert_folds(
            "<?php function compare($a, $b) {
    if ((int) $a === (int) $b) {
        return 0;
    }
    return (int) $a < (int) $b ? -1 : 1;
}",
            "<?php function compare($a, $b) {
    return (int) $a <=> (int) $b;
}",
        );
    }

    #[test]
    fn folds_an_identical_guard_on_untyped_operands() {
        assert_folds(
            "<?php function compare($a, $b) {
    if ($a === $b) {
        return 0;
    }
    return $a < $b ? -1 : 1;
}",
            "<?php function compare($a, $b) {
    return $a <=> $b;
}",
        );
    }

    #[test]
    fn folds_an_identical_if_else_on_string_operands() {
        assert_folds(
            "<?php function compare(string $a, string $b) {
    if ($a === $b) {
        return 0;
    } else {
        return ($a < $b) ? -1 : 1;
    }
}",
            "<?php function compare(string $a, string $b) {
    return $a <=> $b;
}",
        );
    }

    #[test]
    fn leaves_a_guard_returning_another_value_untouched() {
        let source = "<?php function compare($a, $b) {
    if ($a === $b) {
        return -1;
    }
    return $a < $b ? 1 : -1;
}";
        assert_folds(source, source);
    }

    #[test]
    fn leaves_a_smaller_or_equal_ternary_untouched() {
        let source = "<?php function compare($a, $b) {
    if ($a === $b) {
        return 0;
    }
    return $a <= $b ? 1 : -1;
}";
        assert_folds(source, source);
    }

    #[test]
    fn leaves_ternary_values_other_than_1_and_minus_1_untouched() {
        let source = "<?php function compare($a, $b) {
    if ($a === $b) {
        return 0;
    }
    return $a > $b ? 0 : 1;
}";
        assert_folds(source, source);
    }

    #[test]
    fn leaves_a_method_call_operand_untouched_it_would_run_once_less() {
        let source = "<?php function compare($a, $b) {
    if ($a->rank() === $b) {
        return 0;
    }
    return $a->rank() < $b ? -1 : 1;
}";
        assert_folds(source, source);
    }

    #[test]
    fn leaves_a_comment_inside_the_if_untouched() {
        let source = "<?php function compare($a, $b) {
    if ($a === $b) {
        // tie
        return 0;
    }
    return $a < $b ? -1 : 1;
}";
        assert_folds(source, source);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php function compare($a, $b) {
    if ($a == $b) {
        return 0;
    }
    return $a < $b ? -1 : 1;
}";
        assert_rule(&IfToSpaceship::with_version(Version::new(5, 6)), source, source);
    }
}
