//! Replaces the `PHP_ROUND_*` mode constant passed to `round()` with the
//! matching `\RoundingMode` enum case PHP 8.4 added.

use php_parser::ast::{ExprClassConstFetch, IntoNode, Node};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall::{named, single_name_part};
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, identifier, text};
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token};
use rustor_base::rule::internal::tokens;

/// Each rounding mode constant with its `\RoundingMode` case.
const ENUM_CASES: [(&str, &str); 4] = [
    ("PHP_ROUND_HALF_UP", "HalfAwayFromZero"),
    ("PHP_ROUND_HALF_DOWN", "HalfTowardsZero"),
    ("PHP_ROUND_HALF_EVEN", "HalfEven"),
    ("PHP_ROUND_HALF_ODD", "HalfOdd"),
];

/// Replaces `round($x, 0, PHP_ROUND_HALF_UP)` with
/// `round($x, 0, \RoundingMode::HalfAwayFromZero)`.
#[derive(Default)]
pub struct RoundingModeEnum {
    pub php_version: Option<Version>,
}

impl RoundingModeEnum {
    pub fn new(php_version: Option<Version>) -> Self {
        RoundingModeEnum { php_version }
    }
}

impl Rule for RoundingModeEnum {
    fn name(&self) -> &'static str {
        "rounding-mode-enum"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["php_round_half_"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 4)))
        {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if named(node, "round", 3).is_none() {
                return true;
            }
            let Node::ExprFunctionCall(call) = node else {
                return true;
            };
            let Some(Node::Argument(argument)) = call.args.as_mut().and_then(|args| args.get_mut(2)) else {
                return true;
            };
            let Some(constant @ Node::ExprConstFetch(fetch)) = argument.expr.as_ref() else {
                return true;
            };
            // constants are case-sensitive, so only the exact spelling is the mode
            let Some(name) = single_name_part(fetch.r#const.as_ref()).map(|part| text(part.value)) else {
                return true;
            };
            let Some((_, enum_case)) = ENUM_CASES.iter().find(|(constant_name, _)| *constant_name == name) else {
                return true;
            };
            let trivia = leading_token(constant).and_then(|token| token.free_floating);
            argument.expr = Some(
                ExprClassConstFetch {
                    class: Some(fully_qualified_name(arena, "RoundingMode", trivia)),
                    double_colon_tkn: Some(tokens::token(arena, TokenId::T_PAAMAYIM_NEKUDOTAYIM, "::")),
                    r#const: Some(identifier(arena, TokenId::T_STRING, enum_case)),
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

    use super::RoundingModeEnum;
    use rustor_base::testing::assert_rule;

    #[test]
    fn applies() {
        let cases = [
            // replaces half up
            (
                "<?php round(1.5, 0, PHP_ROUND_HALF_UP);",
                r#"<?php round(1.5, 0, \RoundingMode::HalfAwayFromZero);"#,
            ),
            // replaces half down
            (
                "<?php round(1.5, 0, PHP_ROUND_HALF_DOWN);",
                r#"<?php round(1.5, 0, \RoundingMode::HalfTowardsZero);"#,
            ),
            // replaces half even
            (
                "<?php round(1.5, 0, PHP_ROUND_HALF_EVEN);",
                r#"<?php round(1.5, 0, \RoundingMode::HalfEven);"#,
            ),
            // replaces half odd
            (
                "<?php round(1.5, 0, PHP_ROUND_HALF_ODD);",
                r#"<?php round(1.5, 0, \RoundingMode::HalfOdd);"#,
            ),
            // replaces a root qualified constant
            (
                r#"<?php $value = \round($price, 2, \PHP_ROUND_HALF_EVEN);"#,
                r#"<?php $value = \round($price, 2, \RoundingMode::HalfEven);"#,
            ),
            // keeps the spacing before the mode
            (
                "<?php round(
    1.5,
    0,
    PHP_ROUND_HALF_UP
);",
                r#"<?php round(
    1.5,
    0,
    \RoundingMode::HalfAwayFromZero
);"#,
            ),
            // leaves a two-argument call untouched
            ("<?php round(1.5, 0);", "<?php round(1.5, 0);"),
            // leaves a one-argument call untouched
            ("<?php round(1.5);", "<?php round(1.5);"),
            // leaves a variable mode untouched
            (
                "<?php $mode = PHP_ROUND_HALF_DOWN; round(1.5, 0, $mode);",
                "<?php $mode = PHP_ROUND_HALF_DOWN; round(1.5, 0, $mode);",
            ),
            // leaves a string mode untouched
            ("<?php round(1.5, 0, 'invalid');", "<?php round(1.5, 0, 'invalid');"),
            // leaves an unrelated constant untouched
            ("<?php round(1.5, 0, PHP_INT_MAX);", "<?php round(1.5, 0, PHP_INT_MAX);"),
            // leaves a lowercase constant untouched
            (
                "<?php round(1.5, 0, php_round_half_up);",
                "<?php round(1.5, 0, php_round_half_up);",
            ),
            // leaves a named argument call untouched
            (
                "<?php round(1.5, 0, mode: PHP_ROUND_HALF_UP);",
                "<?php round(1.5, 0, mode: PHP_ROUND_HALF_UP);",
            ),
            // leaves a namespaced function untouched
            (
                r#"<?php Money\round(1.5, 0, PHP_ROUND_HALF_UP);"#,
                r#"<?php Money\round(1.5, 0, PHP_ROUND_HALF_UP);"#,
            ),
            // leaves a method call untouched
            (
                "<?php $math->round(1.5, 0, PHP_ROUND_HALF_UP);",
                "<?php $math->round(1.5, 0, PHP_ROUND_HALF_UP);",
            ),
        ];
        for (source, expected) in cases {
            assert_rule(&RoundingModeEnum::default(), source, expected);
        }
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php round(1.5, 0, PHP_ROUND_HALF_UP);";
        assert_rule(&RoundingModeEnum::new(Some(Version::new(8, 3))), source, source);
    }
}
