//! Replaces a PHP 8.4 `RoundingMode` case passed to `round()` with the `PHP_ROUND_*` constant older versions take.

use php_parser::ast::{ExprConstFetch, IntoNode, Node};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::{argument_position, global_call_mut};
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, identifier_name};
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token};

/// Replaces `round(1.5, 0, RoundingMode::HalfAwayFromZero)` with `round(1.5, 0, \PHP_ROUND_HALF_UP)`.
pub struct DowngradeRoundingModeEnum;

/// The constant of a case that has one; the four directed modes PHP 8.4 added have none and are kept.
fn constant(case_name: &str) -> Option<&'static str> {
    match case_name {
        "HalfAwayFromZero" => Some("PHP_ROUND_HALF_UP"),
        "HalfTowardsZero" => Some("PHP_ROUND_HALF_DOWN"),
        "HalfEven" => Some("PHP_ROUND_HALF_EVEN"),
        "HalfOdd" => Some("PHP_ROUND_HALF_ODD"),
        _ => None,
    }
}

impl Rule for DowngradeRoundingModeEnum {
    fn name(&self) -> &'static str {
        "downgrade-rounding-mode-enum"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["roundingmode"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Some((call, _)) = global_call_mut(node, &["round"]) else {
                return true;
            };
            let Some(arguments) = call.args.as_deref_mut() else {
                return true;
            };
            let Some(position) = argument_position(arguments, "mode", 2) else {
                return true;
            };
            let Node::Argument(argument) = &mut arguments[position] else {
                return true;
            };
            let Some(Node::ExprClassConstFetch(fetch)) = &argument.expr else {
                return true;
            };
            let class_name = fetch.class.as_ref().and_then(resolved_name).unwrap_or_default();
            if !class_name
                .strip_prefix('\\')
                .unwrap_or(class_name)
                .eq_ignore_ascii_case("RoundingMode")
            {
                return true;
            }
            let Some(constant) = identifier_name(fetch.r#const.as_ref()).and_then(constant) else {
                return true;
            };
            let trivia = argument
                .expr
                .as_ref()
                .and_then(leading_token)
                .and_then(|token| token.free_floating);
            argument.expr = Some(
                ExprConstFetch {
                    r#const: Some(fully_qualified_name(arena, constant, trivia)),
                    ..Default::default()
                }
                .node(arena),
            );
            changed = true;
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeRoundingModeEnum;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradeRoundingModeEnum, Version::new(8, 5), source, expected);
    }

    #[test]
    fn replaces_each_case_with_a_constant() {
        check(
            "<?php\nround(1.5, 0, \\RoundingMode::HalfAwayFromZero);\nround(1.5, 0, \\RoundingMode::HalfTowardsZero);\nround(1.5, 0, \\RoundingMode::HalfEven);\nround(1.5, 0, \\RoundingMode::HalfOdd);",
            "<?php\nround(1.5, 0, \\PHP_ROUND_HALF_UP);\nround(1.5, 0, \\PHP_ROUND_HALF_DOWN);\nround(1.5, 0, \\PHP_ROUND_HALF_EVEN);\nround(1.5, 0, \\PHP_ROUND_HALF_ODD);",
        );
    }

    #[test]
    fn replaces_an_imported_enum() {
        check(
            "<?php\nnamespace App;\n\nuse RoundingMode;\n\nround(1.5, 0, RoundingMode::HalfAwayFromZero);",
            "<?php\nnamespace App;\n\nuse RoundingMode;\n\nround(1.5, 0, \\PHP_ROUND_HALF_UP);",
        );
    }

    #[test]
    fn replaces_a_named_argument() {
        check(
            "<?php\nround(precision: 0, mode: \\RoundingMode::HalfAwayFromZero, value: 1.5);",
            "<?php\nround(precision: 0, mode: \\PHP_ROUND_HALF_UP, value: 1.5);",
        );
    }

    #[test]
    fn skips_a_case_without_a_constant() {
        check(
            "<?php\nround(1.5, 0, \\RoundingMode::TowardsZero);",
            "<?php\nround(1.5, 0, \\RoundingMode::TowardsZero);",
        );
    }

    #[test]
    fn skips_a_namespaced_class_of_the_same_short_name() {
        check(
            "<?php\nnamespace App;\n\nround(1.5, 0, RoundingMode::HalfEven);",
            "<?php\nnamespace App;\n\nround(1.5, 0, RoundingMode::HalfEven);",
        );
    }

    #[test]
    fn skips_a_mode_passed_through_a_variable() {
        check(
            "<?php\n$mode = \\RoundingMode::HalfTowardsZero;\nround(1.5, 0, $mode);",
            "<?php\n$mode = \\RoundingMode::HalfTowardsZero;\nround(1.5, 0, $mode);",
        );
    }
}
