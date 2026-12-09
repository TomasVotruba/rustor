//! Rewrites the `mb_strpos() !== false` and `mb_strstr() !== false` idioms (or `=== false`, and the
//! loose `!=`/`==` forms, as Rector does) into the `str_contains()` call PHP 8.0 added for them.

use php_parser::ast::Node;
use php_parser::version::Version;

use super::strpos_to_str_contains::{Functions, apply_with};
use crate::rector::{FileContext, Rule};

/// Replaces the `mb_strpos() !== false` idiom with `str_contains()`. An encoding argument is never
/// dropped.
#[derive(Default)]
pub struct MbStrposToStrContains {
    php_version: Option<Version>,
}

impl MbStrposToStrContains {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_version(php_version: Version) -> Self {
        MbStrposToStrContains {
            php_version: Some(php_version),
        }
    }
}

const FUNCTIONS: Functions = Functions {
    position: "mb_strpos",
    search: "mb_strstr",
    skip_empty_needle: false,
};

impl Rule for MbStrposToStrContains {
    fn name(&self) -> &'static str {
        "mb-strpos-to-str-contains"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        apply_with(root, context, self.php_version, &FUNCTIONS);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::MbStrposToStrContains;
    use crate::testing::assert_rule;
    use php_parser::version::Version;

    fn check(source: &str, expected: &str) {
        assert_rule(&MbStrposToStrContains::new(), source, expected);
    }

    #[test]
    fn rewrites_a_not_identical_mb_strpos_comparison() {
        check(
            r"<?php $isMatch = mb_strpos('abc', 'a') !== false;",
            r"<?php $isMatch = str_contains('abc', 'a');",
        );
    }

    #[test]
    fn rewrites_an_identical_mb_strpos_comparison_to_a_negation() {
        check(
            r"<?php $isMatch = mb_strpos($haystack, 'a') === false;",
            r"<?php $isMatch = !str_contains($haystack, 'a');",
        );
    }

    #[test]
    fn rewrites_a_not_identical_mb_strstr_comparison() {
        check(
            r"<?php $isMatch = mb_strstr('abc', 'a') !== false;",
            r"<?php $isMatch = str_contains('abc', 'a');",
        );
    }

    #[test]
    fn rewrites_an_identical_mb_strstr_comparison_to_a_negation() {
        check(
            r"<?php $isMatch = mb_strstr('abc', 'a') === false;",
            r"<?php $isMatch = !str_contains('abc', 'a');",
        );
    }

    #[test]
    fn rewrites_a_yoda_comparison() {
        check(
            r"<?php $isMatch = false !== mb_strpos('abc', 'a');",
            r"<?php $isMatch = str_contains('abc', 'a');",
        );
    }

    #[test]
    fn drops_a_literal_zero_offset() {
        check(
            r"<?php $isMatch = mb_strpos('abc', 'a', 0) !== false;",
            r"<?php $isMatch = str_contains('abc', 'a');",
        );
    }

    #[test]
    fn drops_the_before_needle_flag_of_mb_strstr() {
        check(
            r"<?php $isMatch = mb_strstr('abc', 'a', true) !== false;",
            r"<?php $isMatch = str_contains('abc', 'a');",
        );
    }

    #[test]
    fn rewrites_a_root_qualified_call() {
        check(
            r"<?php $isMatch = \mb_strpos($haystack, 'a') !== false;",
            r"<?php $isMatch = \str_contains($haystack, 'a');",
        );
    }

    #[test]
    fn leaves_a_non_zero_offset_untouched() {
        let source = r"<?php $isMatch = mb_strpos('abc', 'a', 1) !== false;";
        check(source, source);
    }

    #[test]
    fn drops_an_offset_variable_only_ever_set_to_zero() {
        check(
            r"<?php function run($haystack) { $offset = 0; return mb_strpos($haystack, 'a', $offset) !== false; }",
            r"<?php function run($haystack) { $offset = 0; return str_contains($haystack, 'a'); }",
        );
    }

    #[test]
    fn leaves_an_offset_variable_set_to_another_value() {
        let source =
            r"<?php function run($haystack) { $offset = 1; return mb_strpos($haystack, 'a', $offset) !== false; }";
        check(source, source);
    }

    #[test]
    fn leaves_an_offset_variable_reassigned_in_a_loop() {
        let source = r"<?php function run($haystack) { $offset = 0; while (mb_strpos($haystack, 'a', $offset) !== false) { $offset = 2; } }";
        check(source, source);
    }

    #[test]
    fn leaves_an_offset_parameter() {
        let source = r"<?php function run($haystack, $offset) { $offset = 0; return mb_strpos($haystack, 'a', $offset) !== false; }";
        check(source, source);
    }

    #[test]
    fn leaves_an_offset_variable_a_nested_assignment_sets() {
        let source = r"<?php function run($haystack, $flag) { if ($flag) { $offset = 0; } return mb_strpos($haystack, 'a', $offset) !== false; }";
        check(source, source);
    }

    #[test]
    fn leaves_an_offset_variable_read_before_its_assignment() {
        let source =
            r"<?php function run($haystack) { $found = mb_strpos($haystack, 'a', $offset) !== false; $offset = 0; }";
        check(source, source);
    }

    #[test]
    fn leaves_an_offset_variable_in_a_scope_with_hidden_access() {
        let source = r"<?php function run($haystack) { $offset = 0; extract($_GET); return mb_strpos($haystack, 'a', $offset) !== false; }";
        check(source, source);
    }

    #[test]
    fn leaves_an_offset_variable_read_inside_a_closure() {
        let source = r"<?php function run($haystack) { $offset = 0; return function () use ($haystack) { return mb_strpos($haystack, 'a', $offset) !== false; }; }";
        check(source, source);
    }

    #[test]
    fn leaves_an_offset_variable_outside_a_function() {
        let source = r"<?php $offset = 0; $found = mb_strpos($haystack, 'a', $offset) !== false;";
        check(source, source);
    }

    #[test]
    fn leaves_a_variable_offset_untouched() {
        let source = r"<?php $isMatch = mb_strpos('abc', 'a', $offset) !== false;";
        check(source, source);
    }

    #[test]
    fn leaves_an_encoding_argument_untouched() {
        let source = r"<?php $isMatch = mb_strpos('abc', 'a', 0, 'UTF-8') !== false;";
        check(source, source);
    }

    #[test]
    fn rewrites_a_loose_mb_strpos_comparison() {
        check(
            r"<?php $isMatch = mb_strpos('abc', 'a') != false;",
            r"<?php $isMatch = str_contains('abc', 'a');",
        );
    }

    #[test]
    fn rewrites_a_loose_mb_strstr_comparison_with_a_literal_needle() {
        check(
            r"<?php $isMatch = mb_strstr($haystack, 'a') != false;",
            r"<?php $isMatch = str_contains($haystack, 'a');",
        );
    }

    #[test]
    fn rewrites_a_loose_equal_mb_strstr_comparison_to_a_negation() {
        check(
            r"<?php $isMatch = false == mb_strstr($haystack, 'a');",
            r"<?php $isMatch = !str_contains($haystack, 'a');",
        );
    }

    #[test]
    fn rewrites_a_loose_mb_strstr_comparison_with_a_variable_needle() {
        check(
            r"<?php $isMatch = mb_strstr($haystack, $needle) == false;",
            r"<?php $isMatch = !str_contains($haystack, $needle);",
        );
    }

    #[test]
    fn rewrites_a_loose_mb_strstr_comparison_with_a_zero_needle() {
        check(
            r"<?php $isMatch = mb_strstr($haystack, '0') == false;",
            r"<?php $isMatch = !str_contains($haystack, '0');",
        );
    }

    #[test]
    fn rewrites_a_loose_mb_strstr_comparison_with_an_escaped_needle() {
        check(
            r#"<?php $isMatch = mb_strstr($haystack, "\x30") == false;"#,
            r#"<?php $isMatch = !str_contains($haystack, "\x30");"#,
        );
    }

    #[test]
    fn rewrites_a_loose_mb_strstr_comparison_with_a_before_needle_flag() {
        check(
            r"<?php $isMatch = mb_strstr($haystack, 'a', true) != false;",
            r"<?php $isMatch = str_contains($haystack, 'a');",
        );
    }

    #[test]
    fn leaves_a_comparison_against_another_value_untouched() {
        let source = r"<?php $isMatch = mb_strpos('abc', 'a') !== 0;";
        check(source, source);
    }

    #[test]
    fn leaves_a_commented_offset_untouched() {
        let source = r"<?php $isMatch = mb_strpos('abc', 'a', /* start */ 0) !== false;";
        check(source, source);
    }

    #[test]
    fn leaves_a_trailing_comma_call_untouched() {
        let source = r"<?php $isMatch = mb_strpos('abc', 'a', 0,) !== false;";
        check(source, source);
    }

    #[test]
    fn leaves_mb_stripos_untouched() {
        let source = r"<?php $isMatch = mb_stripos('abc', 'a') !== false;";
        check(source, source);
    }

    #[test]
    fn skips_old_version() {
        let source = r"<?php $isMatch = mb_strpos('abc', 'a') !== false;";
        assert_rule(&MbStrposToStrContains::with_version(Version::new(7, 4)), source, source);
    }
}
