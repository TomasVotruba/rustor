//! Turns a ternary picking the larger of two ints, `$value > 100 ? $value :
//! 100`, into `max($value, 100)`. Both operands must provably be ints and
//! side-effect free, as the ternary evaluates the chosen one twice.

use std::collections::HashSet;

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nativetype::{self, Kind};
use rustor_base::rule::internal::nodewalk::{
    comment_text, inspect, leading_token, replace, set_leading_trivia, token_comments, token_text,
};
use rustor_base::rule::internal::{funccall, sideeffect};

/// Replaces a max-picking ternary over ints with `max()`.
#[derive(Default)]
pub struct NumberCompareToMax;

impl NumberCompareToMax {
    pub fn new() -> Self {
        NumberCompareToMax
    }
}

impl Rule for NumberCompareToMax {
    fn name(&self) -> &'static str {
        "number-compare-to-max"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut picked = HashSet::new();
        {
            let resolver = nativetype::LazyResolver::new(root);
            inspect(root, &mut |node| {
                if is_max_ternary(&resolver, node) {
                    picked.insert(address(node));
                }
                true
            });
        }
        if picked.is_empty() {
            return false;
        }
        let arena = context.arena;
        replace(root, &mut |node| {
            if !picked.contains(&address(node)) {
                return None;
            }
            let trivia = leading_token(node).and_then(|leading| leading.free_floating);
            let Node::ExprTernary(ternary) = node else {
                return None;
            };
            let mut first = ternary.if_true.take()?;
            let second = ternary.if_false.take()?;
            set_leading_trivia(arena, &mut first, None);
            let mut call = funccall::new(arena, "max", vec![first, second]);
            set_leading_trivia(arena, &mut call, trivia);
            Some(call)
        });
        true
    }
}

fn is_max_ternary(resolver: &nativetype::Resolver<'_, '_>, node: &Node<'_>) -> bool {
    let Node::ExprTernary(ternary) = node else {
        return false;
    };
    let (Some(if_true), Some(if_false)) = (&ternary.if_true, &ternary.if_false) else {
        return false;
    };
    let Some((larger, smaller)) = ternary.cond.as_ref().and_then(compared_operands) else {
        return false;
    };
    if token_text(larger) != token_text(if_true) || token_text(smaller) != token_text(if_false) {
        return false;
    }
    if [larger, smaller]
        .iter()
        .any(|operand| resolver.kind(operand) != Kind::Int || !sideeffect::pure(Some(operand)))
    {
        return false;
    }
    let leading = leading_token(node);
    leading.is_some() && comment_text(node) == token_comments(leading)
}

/// The operand a comparison expects to be larger and the one it expects to
/// be smaller.
fn compared_operands<'t, 'a>(condition: &'t Node<'a>) -> Option<(&'t Node<'a>, &'t Node<'a>)> {
    match condition {
        Node::ExprBinaryGreater(comparison) => Some((comparison.left.as_ref()?, comparison.right.as_ref()?)),
        Node::ExprBinaryGreaterOrEqual(comparison) => Some((comparison.left.as_ref()?, comparison.right.as_ref()?)),
        Node::ExprBinarySmaller(comparison) => Some((comparison.right.as_ref()?, comparison.left.as_ref()?)),
        Node::ExprBinarySmallerOrEqual(comparison) => Some((comparison.right.as_ref()?, comparison.left.as_ref()?)),
        _ => None,
    }
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&NumberCompareToMax::new(), source, expected);
    }

    #[test]
    fn replaces_a_greater_than_ternary() {
        check(
            "<?php\nfunction run(int $value) {\n    return $value > 100 ? $value : 100;\n}",
            "<?php\nfunction run(int $value) {\n    return max($value, 100);\n}",
        );
    }

    #[test]
    fn replaces_a_greater_or_equal_ternary() {
        check(
            "<?php\nfunction run(int $value) {\n    return $value >= 100 ? $value : 100;\n}",
            "<?php\nfunction run(int $value) {\n    return max($value, 100);\n}",
        );
    }

    #[test]
    fn replaces_a_smaller_than_ternary_written_the_other_way() {
        check(
            "<?php\nfunction run(int $value) {\n    return 100 < $value ? $value : 100;\n}",
            "<?php\nfunction run(int $value) {\n    return max($value, 100);\n}",
        );
    }

    #[test]
    fn replaces_a_ternary_over_two_int_params() {
        check(
            "<?php\nfunction run(int $first, int $second) {\n    $larger = $second <= $first ? $first : $second;\n}",
            "<?php\nfunction run(int $first, int $second) {\n    $larger = max($first, $second);\n}",
        );
    }

    #[test]
    fn keeps_an_untyped_operand() {
        let source = "<?php\nfunction run($value) {\n    return 100 < $value ? $value : 100;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_float_operand() {
        let source = "<?php\nfunction run(float $value) {\n    return $value > 100 ? $value : 100;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_else_value_other_than_the_compared_one() {
        let source = "<?php\nfunction run(int $value) {\n    return $value > 100 ? $value : 55;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_ternary_picking_the_smaller_value() {
        let source = "<?php\nfunction run(int $value) {\n    return $value < 100 ? $value : 100;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_comment_inside_the_ternary() {
        let source = "<?php\nfunction run(int $value) {\n    return $value > 100 ? $value /* own */ : 100;\n}";
        check(source, source);
    }
}
