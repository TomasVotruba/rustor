//! Unrolls the PHP 8.4 `array_find_key()` call into the foreach loop older versions run.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::{ArrayLoop, global_call, rewrite_array_loops};
use rustor_base::rule::internal::nodewalk::inspect;

/// Replaces `$found = array_find_key($items, fn($item) => ...)` with a loop storing the key of the first item
/// passing the callback.
pub struct DowngradeArrayFindKey;

impl Rule for DowngradeArrayFindKey {
    fn name(&self) -> &'static str {
        "downgrade-array-find-key"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["array_find_key"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut has_call = false;
        inspect(root, &mut |node| {
            has_call |= global_call(node, &["array_find_key"]).is_some();
            !has_call
        });
        if !has_call {
            return false;
        }
        rewrite_array_loops(
            context.arena,
            root,
            &ArrayLoop {
                function: "array_find_key",
                initial: "null",
                negated: false,
                hit: |_, key| key.to_string(),
                needs_key: true,
            },
        );
        true
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeArrayFindKey;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradeArrayFindKey, Version::new(8, 5), source, expected);
    }

    #[test]
    fn unrolls_an_assignment() {
        check(
            r#"<?php
function run(array $animals)
{
    $found = array_find_key($animals, fn($animal) => str_starts_with($animal, 'c'));
}"#,
            r#"<?php
function run(array $animals)
{
    $found = null;
    foreach ($animals as $idx => $animal) {
        if (str_starts_with($animal, 'c')) {
            $found = $idx;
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
    return array_find_key($animals, fn($animal, $key) => str_starts_with($animal, 'c') && $key > 0);
}"#,
            r#"<?php
function run(array $animals)
{
    $found = null;
    foreach ($animals as $key => $animal) {
        if (str_starts_with($animal, 'c') && $key > 0) {
            $found = $key;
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
    $found = array_find_key($animals, fn($animal) => $count++ > 0);
}"#;
        check(source, source);
    }

    #[test]
    fn skips_a_result_variable_the_callback_reads() {
        let source = r#"<?php
function run(array $animals)
{
    $found = array_find_key($animals, fn($animal) => $animal === $found);
}"#;
        check(source, source);
    }

    #[test]
    fn skips_a_by_reference_parameter() {
        let source = r#"<?php
function run(array $animals)
{
    $found = array_find_key($animals, fn(&$animal) => $animal > 0);
}"#;
        check(source, source);
    }
}
