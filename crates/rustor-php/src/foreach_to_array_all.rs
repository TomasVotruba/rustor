//! Replaces a foreach that only checks whether every item matches with the PHP 8.4 `array_all()`.

use std::sync::Arc;

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::foreachcallback::{self, Found, Shape};

/// Turns `$all = true; foreach (...) { if (!cond) { $all = false; break; } }` and its early-return form into
/// `array_all($items, fn($item) => cond)`.
#[derive(Default)]
pub struct ForeachToArrayAll {
    php_version: Option<Version>,
    signatures: Option<Arc<Collector>>,
}

impl ForeachToArrayAll {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_version(php_version: Version) -> Self {
        ForeachToArrayAll {
            php_version: Some(php_version),
            signatures: None,
        }
    }

    /// Also types the calls of functions and methods of other scanned files.
    pub fn with_signatures(mut self, signatures: Arc<Collector>) -> Self {
        self.signatures = Some(signatures);
        self
    }
}

impl Rule for ForeachToArrayAll {
    fn name(&self) -> &'static str {
        "foreach-to-array-all"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["foreach"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 4)))
        {
            return false;
        }
        let types = match &self.signatures {
            Some(signatures) => context.types(root, Some(signatures)),
            None => context.file_types_alone(root),
        };
        foreachcallback::rewrite(
            context.arena,
            root,
            &types,
            self.signatures.as_deref(),
            &Shape {
                function: "array_all",
                initial: "true",
                found: Found::False,
                negate: true,
                early_return: "false",
            },
        );
        true
    }
}

#[cfg(test)]
mod tests {
    use super::ForeachToArrayAll;
    use php_parser::version::Version;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&ForeachToArrayAll::new(), source, expected);
    }

    #[test]
    fn folds_a_flag_cleared_on_a_negated_call() {
        check(
            r"<?php
function run(array $animals)
{
    $all = true;
    foreach ($animals as $animal) {
        if (!str_starts_with($animal, 'c')) {
            $all = false;
            break;
        }
    }
    return $all;
}",
            r"<?php
function run(array $animals)
{
    $all = array_all($animals, fn($animal) => str_starts_with($animal, 'c'));
    return $all;
}",
        );
    }

    #[test]
    fn unwraps_a_negated_parenthesized_condition() {
        check(
            r"<?php
function run(array $numbers)
{
    $allGreater = true;
    foreach ($numbers as $number) {
        if (!($number > 10)) {
            $allGreater = false;
            break;
        }
    }
    return $allGreater;
}",
            r"<?php
function run(array $numbers)
{
    $allGreater = array_all($numbers, fn($number) => $number > 10);
    return $allGreater;
}",
        );
    }

    #[test]
    fn negates_a_plain_condition_in_parentheses() {
        check(
            r"<?php
function run(array $animals, array $params)
{
    foreach ($animals as $k => $v) {
        if (!isset($params[$k]) || (string) $params[$k] !== (string) $v) {
            return false;
        }
    }
    return true;
}",
            r"<?php
function run(array $animals, array $params)
{
    return array_all($animals, fn($v, $k) => !(!isset($params[$k]) || (string) $params[$k] !== (string) $v));
}",
        );
    }

    #[test]
    fn negates_a_call_without_parentheses() {
        check(
            r"<?php
function run(array $animals)
{
    foreach ($animals as $animal) {
        if (is_int($animal)) {
            return false;
        }
    }
    return true;
}",
            r"<?php
function run(array $animals)
{
    return array_all($animals, fn($animal) => !is_int($animal));
}",
        );
    }

    #[test]
    fn leaves_an_early_return_of_true_untouched() {
        let source = r"<?php
function run(array $animals)
{
    foreach ($animals as $animal) {
        if ($animal === 'cat') {
            return true;
        }
    }
    return false;
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_flag_set_to_true_untouched() {
        let source = r"<?php
function run(array $animals)
{
    $all = true;
    foreach ($animals as $animal) {
        if ($animal === 'cat') {
            $all = true;
            break;
        }
    }
    return $all;
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_non_array_untouched() {
        let source = r"<?php
function run(iterable $animals)
{
    foreach ($animals as $animal) {
        if ($animal !== 'cat') {
            return false;
        }
    }
    return true;
}";
        check(source, source);
    }

    #[test]
    fn skips_old_version() {
        let source = r"<?php
function run(array $animals)
{
    foreach ($animals as $animal) {
        if ($animal !== 'cat') {
            return false;
        }
    }
    return true;
}";
        assert_rule(&ForeachToArrayAll::with_version(Version::new(8, 3)), source, source);
    }
}
