//! Folds `$value !== 'a' && $value !== 'b' && $value !== 'c'` into
//! `!in_array($value, ['a', 'b', 'c'], true)`, keeping `!=` loose. The subject
//! must be side-effect free, as it is now evaluated once, and each value safe
//! to evaluate up front, as the array no longer short-circuits.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::inarraychain;
use rustor_base::rule::internal::nodeutil::node_id;
use rustor_base::rule::internal::nodewalk::{self, set_leading_trivia};

/// Replaces a repeated `&&` of not-equal comparisons with !in_array().
#[derive(Default)]
pub struct RepeatedAndNotEqualToNotInArray;

impl RepeatedAndNotEqualToNotInArray {
    pub fn new() -> Self {
        RepeatedAndNotEqualToNotInArray
    }
}

impl Rule for RepeatedAndNotEqualToNotInArray {
    fn name(&self) -> &'static str {
        "repeated-and-not-equal-to-not-in-array"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let constant_expressions = inarraychain::constant_expressions(root);
        let mut changed = false;
        nodewalk::replace(root, &mut |node| {
            if constant_expressions.contains(&node_id(node)) {
                return None;
            }
            let (mut call, leading_trivia) = inarraychain::fold(arena, node, join, compare)?;
            set_leading_trivia(arena, &mut call, leading_trivia);
            changed = true;
            Some(funccall::negated(arena, call))
        });
        changed
    }
}

fn join<'t, 'a>(
    node: &'t mut Node<'a>,
) -> Result<(&'t mut Option<Node<'a>>, &'t mut Option<Node<'a>>), &'t mut Node<'a>> {
    match node {
        Node::ExprBinaryBooleanAnd(and) => Ok((&mut and.left, &mut and.right)),
        other => Err(other),
    }
}

fn compare<'t, 'a>(node: &'t mut Node<'a>) -> Option<(&'t mut Option<Node<'a>>, &'t mut Option<Node<'a>>, bool)> {
    match node {
        Node::ExprBinaryNotIdentical(comparison) => Some((&mut comparison.left, &mut comparison.right, true)),
        Node::ExprBinaryNotEqual(comparison) => Some((&mut comparison.left, &mut comparison.right, false)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RepeatedAndNotEqualToNotInArray::new(), source, expected);
    }

    #[test]
    fn folds_not_identical_comparisons_into_a_strict_negated_in_array() {
        check(
            "<?php\nif ($value !== 'a' && $value !== 'b' && $value !== 'c') {}",
            "<?php\nif (!in_array($value, ['a', 'b', 'c'], true)) {}",
        );
    }

    #[test]
    fn folds_not_equal_comparisons_into_a_loose_negated_in_array() {
        check(
            "<?php\nif ($value != 'a' && $value != 'b' && $value <> 'c') {}",
            "<?php\nif (!in_array($value, ['a', 'b', 'c'])) {}",
        );
    }

    #[test]
    fn folds_a_yoda_null_check_of_several_variables() {
        check(
            "<?php\nreturn null !== $first && null !== $second && null !== $third;",
            "<?php\nreturn !in_array(null, [$first, $second, $third], true);",
        );
    }

    #[test]
    fn keeps_a_mix_of_not_equal_and_not_identical() {
        check(
            "<?php\n$is = $value != 'a' && $value != 'b' && $value !== null;",
            "<?php\n$is = $value != 'a' && $value != 'b' && $value !== null;",
        );
    }

    #[test]
    fn keeps_two_comparisons() {
        check(
            "<?php\n$is = $value !== 'a' && $value !== 'b';",
            "<?php\n$is = $value !== 'a' && $value !== 'b';",
        );
    }

    #[test]
    fn keeps_a_value_the_chain_would_short_circuit_before_calling() {
        check(
            "<?php\n$is = null !== $a && null !== $b && null !== $b->get();",
            "<?php\n$is = null !== $a && null !== $b && null !== $b->get();",
        );
    }

    #[test]
    fn keeps_a_property_default() {
        let source = "<?php\nclass Env {\n    public static $is = ENV !== 'a' && ENV !== 'b' && ENV !== 'c';\n}";
        check(source, source);
    }

    #[test]
    fn folds_comparisons_of_a_static_property() {
        check(
            "<?php\nreturn self::$type !== 'a' && self::$type !== 'b' && self::$type !== 'c';",
            "<?php\nreturn !in_array(self::$type, ['a', 'b', 'c'], true);",
        );
    }
}
