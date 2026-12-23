//! Unrolls the PHP 8.4 `array_find()` call into the foreach loop older versions run.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::{ArrayLoop, global_call, rewrite_array_loops};
use rustor_base::rule::internal::nodewalk::inspect;

/// Replaces `$found = array_find($items, fn($item) => ...)` with a loop storing the first item passing the callback.
pub struct DowngradeArrayFind;

impl Rule for DowngradeArrayFind {
    fn name(&self) -> &'static str {
        "downgrade-array-find"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["array_find"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut called = false;
        inspect(root, &mut |node| {
            called = called || global_call(node, &["array_find"]).is_some();
            !called
        });
        if !called {
            return false;
        }
        rewrite_array_loops(
            context.arena,
            root,
            &ArrayLoop {
                function: "array_find",
                initial: "null",
                negated: false,
                hit: |value, _| value.to_string(),
                needs_key: false,
            },
        );
        true
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeArrayFind;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradeArrayFind, Version::new(8, 5), source, expected);
    }

    #[test]
    fn unrolls_an_assignment() {
        check(
            r#"<?php
function run(array $animals)
{
    $found = array_find($animals, fn($animal) => str_starts_with($animal, 'c'));
}"#,
            r#"<?php
function run(array $animals)
{
    $found = null;
    foreach ($animals as $animal) {
        if (str_starts_with($animal, 'c')) {
            $found = $animal;
            break;
        }
    }
}"#,
        );
    }

    #[test]
    fn unrolls_a_return_with_a_key() {
        check(
            r#"<?php
function run(array $animals)
{
    return array_find($animals, fn($animal, $key) => str_starts_with($animal, 'c') && $key > 0);
}"#,
            r#"<?php
function run(array $animals)
{
    $found = null;
    foreach ($animals as $key => $animal) {
        if (str_starts_with($animal, 'c') && $key > 0) {
            $found = $animal;
            break;
        }
    }
    return $found;
}"#,
        );
    }

    #[test]
    fn skips_a_callback_writing_a_variable() {
        let source = r#"<?php
function run(array $animals)
{
    $found = array_find($animals, fn($animal) => $count++ > 0);
}"#;
        check(source, source);
    }

    #[test]
    fn skips_a_result_variable_the_callback_reads() {
        let source = r#"<?php
function run(array $animals)
{
    $found = array_find($animals, fn($animal) => $animal === $found);
}"#;
        check(source, source);
    }

    #[test]
    fn skips_a_by_reference_parameter() {
        let source = r#"<?php
function run(array $animals)
{
    $found = array_find($animals, fn(&$animal) => $animal > 0);
}"#;
        check(source, source);
    }
}
