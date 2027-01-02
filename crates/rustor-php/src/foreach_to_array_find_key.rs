//! Replaces a foreach that only looks up the key of the first matching item with the PHP 8.4 `array_find_key()`.

use std::sync::Arc;

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::foreachcallback::{self, Found, Shape};

/// Turns `$found = null; foreach (... as $key => $item) { if (cond) { $found = $key; break; } }` into `array_find_key($items, fn($item) => cond)`.
#[derive(Default)]
pub struct ForeachToArrayFindKey {
    php_version: Option<Version>,
    signatures: Option<Arc<Collector>>,
}

impl ForeachToArrayFindKey {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_version(php_version: Version) -> Self {
        ForeachToArrayFindKey {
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

impl Rule for ForeachToArrayFindKey {
    fn name(&self) -> &'static str {
        "foreach-to-array-find-key"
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
                function: "array_find_key",
                initial: "null",
                found: Found::Key,
                negate: false,
                early_return: "",
            },
        );
        true
    }
}

#[cfg(test)]
mod tests {
    use super::ForeachToArrayFindKey;
    use php_parser::version::Version;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&ForeachToArrayFindKey::new(), source, expected);
    }

    #[test]
    fn folds_a_first_match_key_lookup() {
        check(
            r"<?php
function run(array $animals)
{
    $found = null;
    foreach ($animals as $index => $animal) {
        if (str_starts_with($animal, 'c')) {
            $found = $index;
            break;
        }
    }
    return $found;
}",
            r"<?php
function run(array $animals)
{
    $found = array_find_key($animals, fn($animal) => str_starts_with($animal, 'c'));
    return $found;
}",
        );
    }

    #[test]
    fn passes_the_key_when_the_condition_reads_it() {
        check(
            r"<?php
function run(array $animals)
{
    $found = null;
    foreach ($animals as $index => $animal) {
        if (str_starts_with($animal, 'c') && $index === 1) {
            $found = $index;
            break;
        }
    }
    return $found;
}",
            r"<?php
function run(array $animals)
{
    $found = array_find_key($animals, fn($animal, $index) => str_starts_with($animal, 'c') && $index === 1);
    return $found;
}",
        );
    }

    #[test]
    fn leaves_a_lookup_storing_the_value_untouched() {
        let source = r"<?php
function run(array $animals)
{
    $found = null;
    foreach ($animals as $animal) {
        if ($animal === 'cat') {
            $found = $animal;
            break;
        }
    }
    return $found;
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_lookup_whose_key_is_read_after_the_loop_untouched() {
        let source = r"<?php
function run(array $animals)
{
    $found = null;
    foreach ($animals as $index => $animal) {
        if ($animal === 'cat') {
            $found = $index;
            break;
        }
    }
    return $index;
}";
        check(source, source);
    }

    #[test]
    fn skips_old_version() {
        let source = r"<?php
function run(array $animals)
{
    $found = null;
    foreach ($animals as $index => $animal) {
        if ($animal === 'cat') {
            $found = $index;
            break;
        }
    }
    return $found;
}";
        assert_rule(&ForeachToArrayFindKey::with_version(Version::new(8, 3)), source, source);
    }
}
