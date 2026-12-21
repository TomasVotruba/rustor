//! Spells out the abbreviated operator passed to `version_compare()`, which
//! PHP 8.1 stopped accepting.

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::{funccall, nodewalk, tokens};

/// Each abbreviation with the operator Rector streamlines it to: the one PHP
/// before 8.1 resolved it to, and "gte" and "lte" to "ge" and "le".
const FULL_OPERATORS: [(&str, &str); 7] = [
    ("gte", "ge"),
    ("lte", "le"),
    ("", "<"),
    ("!", "!="),
    ("g", "gt"),
    ("l", "lt"),
    ("n", "ne"),
];

/// Replaces `version_compare($a, $b, 'g')` with `version_compare($a, $b, 'gt')`.
#[derive(Default)]
pub struct VersionCompareFuncCallArgument {
    php_version: Option<Version>,
}

impl VersionCompareFuncCallArgument {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_version(php_version: Version) -> Self {
        VersionCompareFuncCallArgument {
            php_version: Some(php_version),
        }
    }
}

impl Rule for VersionCompareFuncCallArgument {
    fn name(&self) -> &'static str {
        "version-compare-func-call-argument"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["version_compare"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 0)))
        {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            if funccall::named(node, "version_compare", 3).is_none() {
                return true;
            }
            let Node::ExprFunctionCall(call) = node else {
                return true;
            };
            let Some(Node::Argument(argument)) = call.args.as_mut().and_then(|args| args.get_mut(2)) else {
                return true;
            };
            // a quoted string literal is rewritten, keeping its quote style
            let Some(Node::ScalarString(literal)) = argument.expr.as_mut() else {
                return true;
            };
            let Some(string_token) = literal.string_tkn else {
                return true;
            };
            if literal.minus_tkn.is_some() {
                return true;
            }
            let quoted = text(string_token.value);
            let bytes = quoted.as_bytes();
            if bytes.len() < 2 || (bytes[0] != b'\'' && bytes[0] != b'"') || bytes[bytes.len() - 1] != bytes[0] {
                return true;
            }
            let quote = &quoted[..1];
            let inner = &quoted[1..quoted.len() - 1];
            let Some((_, operator)) = FULL_OPERATORS.iter().find(|(short, _)| *short == inner) else {
                return true;
            };
            let replaced = format!("{quote}{operator}{quote}");
            let token = tokens::with_value(arena, string_token, &replaced);
            literal.string_tkn = Some(token);
            literal.value = token.value;
            changed = true;
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::VersionCompareFuncCallArgument;
    use rustor_base::testing::assert_rule;

    fn assert(source: &str, expected: &str) {
        assert_rule(&VersionCompareFuncCallArgument::new(), source, expected);
    }

    #[test]
    fn spells_out_g() {
        assert(
            r"<?php version_compare(PHP_VERSION, '5.6', 'g');",
            r"<?php version_compare(PHP_VERSION, '5.6', 'gt');",
        );
    }

    #[test]
    fn spells_out_l() {
        assert(
            r"<?php version_compare(PHP_VERSION, '5.6', 'l');",
            r"<?php version_compare(PHP_VERSION, '5.6', 'lt');",
        );
    }

    #[test]
    fn spells_out_n() {
        assert(
            r"<?php version_compare(PHP_VERSION, '5.6', 'n');",
            r"<?php version_compare(PHP_VERSION, '5.6', 'ne');",
        );
    }

    #[test]
    fn spells_out_the_exclamation_mark() {
        assert(
            r"<?php version_compare(1, 2, '!');",
            r"<?php version_compare(1, 2, '!=');",
        );
    }

    #[test]
    fn keeps_double_quotes() {
        assert(
            r#"<?php \version_compare($a, $b, "g");"#,
            r#"<?php \version_compare($a, $b, "gt");"#,
        );
    }

    #[test]
    fn streamlines_gte_to_ge_as_rector_does() {
        assert(
            r"<?php version_compare(PHP_VERSION, '5.6', 'gte');",
            r"<?php version_compare(PHP_VERSION, '5.6', 'ge');",
        );
    }

    #[test]
    fn spells_the_empty_operator_as_less_than_the_first_operator_it_prefixed() {
        assert(
            r"<?php version_compare(1, 2, '');",
            r"<?php version_compare(1, 2, '<');",
        );
    }

    #[test]
    fn leaves_a_full_operator_untouched() {
        assert(
            r"<?php version_compare(PHP_VERSION, '5.6', 'ge');",
            r"<?php version_compare(PHP_VERSION, '5.6', 'ge');",
        );
    }

    #[test]
    fn leaves_a_variable_operator_untouched() {
        assert(
            r"<?php version_compare($a, $b, $operator);",
            r"<?php version_compare($a, $b, $operator);",
        );
    }

    #[test]
    fn leaves_a_two_argument_call_untouched() {
        assert(r"<?php version_compare($a, $b);", r"<?php version_compare($a, $b);");
    }

    #[test]
    fn leaves_a_first_class_callable_untouched() {
        assert(
            r"<?php $callable = version_compare(...);",
            r"<?php $callable = version_compare(...);",
        );
    }

    #[test]
    fn leaves_a_namespaced_function_untouched() {
        assert(
            r"<?php Semver\version_compare($a, $b, 'g');",
            r"<?php Semver\version_compare($a, $b, 'g');",
        );
    }

    #[test]
    fn skips_old_version() {
        let source = r"<?php version_compare(PHP_VERSION, '5.6', 'g');";
        assert_rule(
            &VersionCompareFuncCallArgument::with_version(Version::new(7, 4)),
            source,
            source,
        );
    }
}
