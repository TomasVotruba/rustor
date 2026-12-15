//! Pushes a `!` into a bracketed `&&` of two operands with De Morgan's law:
//! `!(!empty($a) && !in_array($b, $a))` becomes `empty($a) || in_array($b, $a)`.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::demorgan;

/// Replaces `!($a && $b)` with `!$a || !$b`.
pub struct NegatedAndsToPositiveOrs;

impl Rule for NegatedAndsToPositiveOrs {
    fn name(&self) -> &'static str {
        "negated-ands-to-positive-ors"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        demorgan::apply(context.arena, root, true);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::NegatedAndsToPositiveOrs;
    use rustor_base::testing::assert_rule;

    fn assert(source: &str, expected: &str) {
        assert_rule(&NegatedAndsToPositiveOrs, source, expected);
    }

    #[test]
    fn drops_negations_of_both_operands() {
        assert(
            "<?php\nreturn !(!empty($limit) && !in_array($id, $limit));",
            "<?php\nreturn empty($limit) || in_array($id, $limit);",
        );
    }

    #[test]
    fn flips_identical_comparisons() {
        assert(
            "<?php\n$d = !($a === null && $b !== $c);",
            "<?php\n$d = $a !== null || $b === $c;",
        );
    }

    #[test]
    fn puts_the_or_in_brackets_inside_an_and() {
        assert(
            "<?php\nif (!($a === 1 && $b === 2) && $c) {}",
            "<?php\nif (($a !== 1 || $b !== 2) && $c) {}",
        );
        assert("<?php\nif ($c && ! ($a && $b)) {}", "<?php\nif ($c && (!$a || !$b)) {}");
    }

    #[test]
    fn puts_the_or_in_brackets_on_the_right_of_an_or_only() {
        assert(
            "<?php\n$d = $c || !($a && $b);\n$e = !($a && $b) || $c;",
            "<?php\n$d = $c || (!$a || !$b);\n$e = !$a || !$b || $c;",
        );
    }

    #[test]
    fn writes_a_multiline_condition_on_one_line() {
        assert("<?php\n$d = !($a &&\n    $b);", "<?php\n$d = !$a || !$b;");
    }

    #[test]
    fn negates_each_untyped_ordering_comparison_which_differs_for_nan_when_flipped() {
        assert(
            "<?php\n$result = !($a > 20 && $b <= 50);",
            "<?php\n$result = !($a > 20) || !($b <= 50);",
        );
    }

    #[test]
    fn flips_ordering_comparisons_of_proven_ints() {
        assert(
            "<?php\nfunction run(int $a, int $b) {\n    return !($a > 20 && $b <= 50);\n}",
            "<?php\nfunction run(int $a, int $b) {\n    return $a <= 20 || $b > 50;\n}",
        );
    }

    #[test]
    fn flips_only_the_ordering_comparison_of_proven_ints() {
        assert(
            "<?php\nfunction run(int $a, $b) {\n    return !($a > 20 && $b <= 50);\n}",
            "<?php\nfunction run(int $a, $b) {\n    return $a <= 20 || !($b <= 50);\n}",
        );
    }

    #[test]
    fn keeps_a_chain_of_three() {
        assert(
            "<?php\n$result = !($a === 1 && $b === 2 && $c === 3);",
            "<?php\n$result = !($a === 1 && $b === 2 && $c === 3);",
        );
    }

    #[test]
    fn keeps_a_negated_or() {
        assert(
            "<?php\n$result = !($a === 1 || $b === 2);",
            "<?php\n$result = !($a === 1 || $b === 2);",
        );
    }
}
