//! Replaces a ternary that compares two values and yields one of the same two
//! either way with the value it always yields: `$a !== $b ? $a : $b` is `$a`,
//! and `$a === $b ? $a : $b` is `$b`. On floats `-0.0 === 0.0`, so one operand
//! must provably hold no float.

use std::collections::HashMap;

use php_parser::ast::{ExprTernary, Node};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::flow::Atom;
use rustor_base::rule::internal::nodeutil::node_id;
use rustor_base::rule::internal::types::Types;
use rustor_base::rule::internal::{funccall, nodewalk};

/// Replaces `$a !== $b ? $a : $b` with `$a`.
pub struct SimplifyTautologyTernary;

impl Rule for SimplifyTautologyTernary {
    fn name(&self) -> &'static str {
        "simplify-tautology-ternary"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let decisions = decide(root, context);
        if decisions.is_empty() {
            return false;
        }
        let arena = context.arena;
        nodewalk::replace(root, &mut |node| {
            let keep_if_true = *decisions.get(&node_id(node))?;
            let trivia = nodewalk::leading_token(node).and_then(|leading| leading.free_floating);
            let Node::ExprTernary(ternary) = node else {
                return None;
            };
            let mut kept = if keep_if_true {
                ternary.if_true.take()?
            } else {
                ternary.if_false.take()?
            };
            if nodewalk::leading_token(&kept).is_some() {
                nodewalk::set_leading_trivia(arena, &mut kept, trivia);
            }
            Some(kept)
        });
        true
    }
}

/// The ternaries to simplify, by address, each with whether its if branch is kept.
fn decide<'a>(root: &Node<'a>, context: &FileContext<'a>) -> HashMap<usize, bool> {
    let types = context.file_object_types(root);
    let mut decisions = HashMap::new();
    nodewalk::inspect(root, &mut |node| {
        if let Node::ExprTernary(ternary) = node
            && let Some(keep_if_true) = simplify(node, ternary, &types)
        {
            decisions.insert(node_id(node), keep_if_true);
        }
        true
    });
    decisions
}

fn simplify(node: &Node<'_>, ternary: &ExprTernary<'_>, types: &Types<'_>) -> Option<bool> {
    let if_true = ternary.if_true.as_ref()?;
    let if_false = ternary.if_false.as_ref()?;
    let mut condition = ternary.cond.as_ref()?;
    if let Node::ExprBrackets(brackets) = condition {
        condition = brackets.expr.as_ref()?;
    }
    let (left, right, not_identical) = match condition {
        Node::ExprBinaryNotIdentical(comparison) => (comparison.left.as_ref()?, comparison.right.as_ref()?, true),
        Node::ExprBinaryIdentical(comparison) => (comparison.left.as_ref()?, comparison.right.as_ref()?, false),
        _ => return None,
    };
    if !matches_branches(left, right, if_true, if_false) {
        return None;
    }
    if may_hold_float(left, types) && may_hold_float(right, types) {
        return None;
    }
    // a comment anywhere but before the ternary would be dropped
    if nodewalk::comment_text(node) != nodewalk::token_comments(nodewalk::leading_token(node)) {
        return None;
    }
    Some(not_identical)
}

/// Whether the compared operands are the two branches, in either order.
fn matches_branches(left: &Node<'_>, right: &Node<'_>, if_true: &Node<'_>, if_false: &Node<'_>) -> bool {
    let (left_text, right_text) = (nodewalk::token_text(left), nodewalk::token_text(right));
    let (if_text, else_text) = (nodewalk::token_text(if_true), nodewalk::token_text(if_false));
    (left_text == if_text && right_text == else_text) || (right_text == if_text && left_text == else_text)
}

/// Whether an expression is not proven to hold no float; an array counts when
/// any of its items may hold one.
fn may_hold_float(expr: &Node<'_>, types: &Types<'_>) -> bool {
    if let Node::ExprBrackets(brackets) = expr {
        return brackets.expr.as_ref().is_none_or(|inner| may_hold_float(inner, types));
    }
    if funccall::is_constant(expr, "null") {
        return false;
    }
    let Some(known) = types.bound(expr) else {
        return true;
    };
    if known.is(&Atom::ARRAY) {
        let Node::ExprArray(array) = expr else {
            return true;
        };
        array.items.iter().flatten().any(|item| {
            let Node::ExprArrayItem(item) = item else {
                return false;
            };
            let Some(value) = item.val.as_ref() else {
                return false;
            };
            item.ellipsis_tkn.is_some() || may_hold_float(value, types)
        })
    } else {
        known.is_never()
            || known.atoms().iter().any(|atom| {
                !atom.is_object() && !matches!(atom.base(), Atom::Int | Atom::String | Atom::True | Atom::False)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::SimplifyTautologyTernary;
    use rustor_base::testing::assert_rule;

    fn assert(source: &str, expected: &str) {
        assert_rule(&SimplifyTautologyTernary, source, expected);
    }

    #[test]
    fn keeps_the_if_branch_of_a_not_identical_comparison() {
        assert(
            "<?php\nfunction run() {\n    $first = 1;\n    $second = 2;\n    $value = ($first !== $second) ? $first : $second;\n}",
            "<?php\nfunction run() {\n    $first = 1;\n    $second = 2;\n    $value = $first;\n}",
        );
    }

    #[test]
    fn matches_operands_in_swapped_order() {
        assert(
            "<?php\nfunction run() {\n    $first = 1;\n    $second = 2;\n    $value = ($second !== $first) ? $first : $second;\n}",
            "<?php\nfunction run() {\n    $first = 1;\n    $second = 2;\n    $value = $first;\n}",
        );
    }

    #[test]
    fn keeps_the_else_branch_of_an_identical_comparison() {
        assert(
            "<?php\nfunction run() {\n    $first = 1;\n    $second = 2;\n    $value = $second === $first ? $second : $first;\n}",
            "<?php\nfunction run() {\n    $first = 1;\n    $second = 2;\n    $value = $first;\n}",
        );
    }

    #[test]
    fn simplifies_when_one_side_is_a_non_float_literal() {
        assert("<?php\n$value = $value === 0 ? 0 : $value;", "<?php\n$value = $value;");
    }

    #[test]
    fn keeps_a_comparison_of_two_operands_that_may_be_floats() {
        assert(
            "<?php\n$value = $first === $second ? $second : $first;",
            "<?php\n$value = $first === $second ? $second : $first;",
        );
    }

    #[test]
    fn keeps_a_comparison_against_a_float_literal() {
        assert(
            "<?php\n$value = $rounded === 0.0 ? 0.0 : $rounded;",
            "<?php\n$value = $rounded === 0.0 ? 0.0 : $rounded;",
        );
    }

    #[test]
    fn keeps_a_comparison_against_an_array_holding_a_float() {
        assert(
            "<?php\n$value = $values === [0.0] ? [0.0] : $values;",
            "<?php\n$value = $values === [0.0] ? [0.0] : $values;",
        );
    }

    #[test]
    fn rewrites_a_ternary_over_a_call_as_rector_does() {
        assert(
            "<?php\n$value = $this->bar() === '' ? '' : $this->bar();",
            "<?php\n$value = $this->bar();",
        );
    }

    #[test]
    fn keeps_a_loose_comparison() {
        assert(
            "<?php\n$value = $first != $second ? $first : $second;",
            "<?php\n$value = $first != $second ? $first : $second;",
        );
    }

    #[test]
    fn keeps_a_ternary_yielding_something_else() {
        assert(
            "<?php\n$value = $first !== $second ? $first : $third;",
            "<?php\n$value = $first !== $second ? $first : $third;",
        );
    }

    #[test]
    fn keeps_a_ternary_with_a_comment_inside() {
        assert(
            "<?php\n$value = $first !== $second ? $first /* kept */ : $second;",
            "<?php\n$value = $first !== $second ? $first /* kept */ : $second;",
        );
    }
}
