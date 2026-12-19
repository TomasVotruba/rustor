//! Pushes a `!` into a bracketed `||` of two operands with De Morgan's law:
//! `!($a === null || $b !== $c)` becomes `$a !== null && $b === $c`.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::demorgan;

/// Replaces `!($a || $b)` with `!$a && !$b`.
pub struct SimplifyDeMorganBinary;

impl Rule for SimplifyDeMorganBinary {
    fn name(&self) -> &'static str {
        "simplify-de-morgan-binary"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        demorgan::apply(context.arena, root, false);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::SimplifyDeMorganBinary;
    use rustor_base::testing::assert_rule;

    fn assert(source: &str, expected: &str) {
        assert_rule(&SimplifyDeMorganBinary, source, expected);
    }

    #[test]
    fn flips_identical_comparisons() {
        assert(
            "<?php\n$d = !($a === null || $b !== $c);",
            "<?php\n$d = $a !== null && $b === $c;",
        );
    }

    #[test]
    fn drops_a_negation_operand() {
        assert("<?php\n$e = !(!$a || $b != $c);", "<?php\n$e = $a && $b == $c;");
    }

    #[test]
    fn keeps_instanceof_operands() {
        assert(
            "<?php\nreturn !($node instanceof Name || $node instanceof StaticCall);",
            "<?php\nreturn !($node instanceof Name || $node instanceof StaticCall);",
        );
    }

    #[test]
    fn negates_a_call_operand_inside_an_and() {
        assert(
            "<?php\nif (!(!isset($a) || $this->has($b)) && $c) {}",
            "<?php\nif (isset($a) && !$this->has($b) && $c) {}",
        );
    }

    #[test]
    fn keeps_the_brackets_on_the_right_of_an_and() {
        assert(
            "<?php\nif ($c &&\n    !($a === 0 || $this->has($b))) {}",
            "<?php\nif ($c &&\n    ($a !== 0 && !$this->has($b))) {}",
        );
    }

    #[test]
    fn keeps_untyped_ordering_comparisons_which_differ_for_nan_when_flipped() {
        assert(
            "<?php\n$result = !($a > 20 || $b <= 50);",
            "<?php\n$result = !($a > 20 || $b <= 50);",
        );
    }

    #[test]
    fn flips_ordering_comparisons_of_proven_ints() {
        assert(
            "<?php\nfunction run(int $a, int $b) {\n    return !($a > 20 || $b <= 50);\n}",
            "<?php\nfunction run(int $a, int $b) {\n    return $a <= 20 && $b > 50;\n}",
        );
    }

    #[test]
    fn keeps_an_ordering_comparison_of_ints_next_to_an_unproven_one() {
        assert(
            "<?php\nfunction run(int $a, float $b) {\n    return !($a > 20 || $b <= 50);\n}",
            "<?php\nfunction run(int $a, float $b) {\n    return !($a > 20 || $b <= 50);\n}",
        );
    }

    #[test]
    fn keeps_operands_that_only_gain_a_negation() {
        assert(
            "<?php\n$d = !($a || $b);\n$e = !(is_array($a) || $a instanceof ArrayAccess);",
            "<?php\n$d = !($a || $b);\n$e = !(is_array($a) || $a instanceof ArrayAccess);",
        );
    }

    #[test]
    fn keeps_an_operand_that_would_be_negated_in_brackets() {
        assert(
            "<?php\n$d = !(($a && $b) || $c === 5);\n$e = !(($v = $this->value()) || $c === 5);\n$f = !($a ** 2 || $c === 5);",
            "<?php\n$d = !(($a && $b) || $c === 5);\n$e = !(($v = $this->value()) || $c === 5);\n$f = !($a ** 2 || $c === 5);",
        );
    }

    #[test]
    fn negates_one_operand_when_the_other_flips() {
        assert("<?php\n$d = !($a || $b !== null);", "<?php\n$d = !$a && $b === null;");
    }

    #[test]
    fn keeps_a_chain_of_three() {
        assert(
            "<?php\nreturn !($a === 1 || $b === 2 || $c === 3);",
            "<?php\nreturn !($a === 1 || $b === 2 || $c === 3);",
        );
    }

    #[test]
    fn keeps_a_negated_and() {
        assert(
            "<?php\n$d = !($a === null && $b === $c);",
            "<?php\n$d = !($a === null && $b === $c);",
        );
    }

    #[test]
    fn keeps_a_comment_inside() {
        assert(
            "<?php\n$d = !($a === null /* or */ || $b === $c);",
            "<?php\n$d = !($a === null /* or */ || $b === $c);",
        );
    }

    #[test]
    fn keeps_a_negation_where_the_and_would_bind_looser() {
        assert(
            "<?php\n$d = !($a === 1 || $b === 2) + 1;",
            "<?php\n$d = !($a === 1 || $b === 2) + 1;",
        );
    }
}
