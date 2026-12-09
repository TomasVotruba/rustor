//! Drops a `true` operand of `&&`: `true && $a` and `$a && true` become `$a`.
//! `&&` always yields a bool while `$a` may not, so the operand is only kept on
//! its own when its syntax proves it a bool, or when the `&&` sits where only
//! its truthiness counts - a condition, or an operand of `!`, `&&` or `||`.

use std::collections::HashSet;

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::boolexpr::{is_bool, is_true};
use rustor_base::rule::internal::nodewalk::{inspect, leading_token, replace, set_leading_trivia};

/// Removes `&& true` and `true &&`.
#[derive(Default)]
pub struct RemoveAndTrue;

impl RemoveAndTrue {
    pub fn new() -> Self {
        RemoveAndTrue
    }
}

impl Rule for RemoveAndTrue {
    fn name(&self) -> &'static str {
        "remove-and-true"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let conditions = collect_conditions(root);
        let arena = context.arena;
        let mut changed = false;
        replace(root, &mut |node| {
            let is_condition = conditions.contains(&address(node));
            let Node::ExprBinaryBooleanAnd(and) = node else {
                return None;
            };
            let (left, right) = (and.left.as_ref()?, and.right.as_ref()?);
            let drop_left = if is_all_true(left) {
                true
            } else if is_all_true(right) {
                false
            } else {
                return None;
            };
            let kept = if drop_left { right } else { left };
            if !is_bool(kept) && !is_condition {
                return None;
            }
            if drop_left {
                // the kept operand moves into the place of the dropped one
                let trivia = leading_token(left).map(|token| token.free_floating);
                let mut kept = and.right.take()?;
                if let Some(trivia) = trivia
                    && leading_token(&kept).is_some()
                {
                    set_leading_trivia(arena, &mut kept, trivia);
                }
                changed = true;
                return Some(kept);
            }
            let kept = and.left.take();
            changed |= kept.is_some();
            kept
        });
        changed
    }
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

/// Whether an expression is `true` or an `&&` chain of them.
fn is_all_true(expr: &Node<'_>) -> bool {
    if is_true(expr) {
        return true;
    }
    matches!(expr, Node::ExprBinaryBooleanAnd(and)
        if and.left.as_ref().is_some_and(is_all_true) && and.right.as_ref().is_some_and(is_all_true))
}

/// The expressions whose value only counts as a bool.
fn collect_conditions(root: &Node<'_>) -> HashSet<usize> {
    let mut conditions = HashSet::new();
    let mut mark = |expr: Option<&Node<'_>>| {
        let mut expr = expr;
        while let Some(Node::ExprBrackets(brackets)) = expr {
            expr = brackets.expr.as_ref();
        }
        if let Some(expr) = expr {
            conditions.insert(address(expr));
        }
    };
    inspect(root, &mut |node| {
        match node {
            Node::StmtIf(node) => mark(node.cond.as_ref()),
            Node::StmtElseIf(node) => mark(node.cond.as_ref()),
            Node::StmtWhile(node) => mark(node.cond.as_ref()),
            Node::StmtDo(node) => mark(node.cond.as_ref()),
            Node::ExprTernary(node) if node.if_true.is_some() => mark(node.cond.as_ref()),
            Node::ExprBooleanNot(node) => mark(node.expr.as_ref()),
            Node::ExprBinaryBooleanAnd(node) => {
                mark(node.left.as_ref());
                mark(node.right.as_ref());
            }
            Node::ExprBinaryBooleanOr(node) => {
                mark(node.left.as_ref());
                mark(node.right.as_ref());
            }
            _ => {}
        }
        true
    });
    conditions
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveAndTrue::new(), source, expected);
    }

    #[test]
    fn drops_true_operands_next_to_a_comparison() {
        check(
            r"<?php
$isTrue = true && 5 === 1;
$isFalse = true && true && 5 === 1;
$isBoth = true && true;
$isLast = isset($value) && TRUE;",
            r"<?php
$isTrue = 5 === 1;
$isFalse = 5 === 1;
$isBoth = true;
$isLast = isset($value);",
        );
    }

    #[test]
    fn drops_true_where_only_truthiness_counts() {
        check(
            r"<?php
if ($value && true) {
    return 1;
}
while (true && $next) {
}
$result = ($value && true) ? 1 : 2;
$negated = !(true && $value);
$both = $other || ($value && true);",
            r"<?php
if ($value) {
    return 1;
}
while ($next) {
}
$result = ($value) ? 1 : 2;
$negated = !($value);
$both = $other || ($value);",
        );
    }

    #[test]
    fn keeps_true_next_to_an_operand_that_may_not_be_a_bool() {
        let source = r"<?php
$result = true && $value;
$other = getValue() && true;
return $value && true;";
        check(source, source);
    }

    #[test]
    fn keeps_an_and_without_a_true_operand() {
        let source = r"<?php
$result = !$this->isBoolAssert && $expected;";
        check(source, source);
    }
}
