//! Unrolls the PHP 8.4 `array_any()` call into the foreach loop older versions run.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::{ArrayLoop, global_call, rewrite_array_loops};
use rustor_base::rule::internal::nodewalk::inspect;

/// Replaces `$found = array_any($items, fn($item) => ...)` with a loop setting it to true at the first item
/// passing the callback.
pub struct DowngradeArrayAny;

impl Rule for DowngradeArrayAny {
    fn name(&self) -> &'static str {
        "downgrade-array-any"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["array_any"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut found = false;
        inspect(root, &mut |node| {
            found |= global_call(node, &["array_any"]).is_some();
            !found
        });
        if !found {
            return false;
        }
        rewrite_array_loops(
            context.arena,
            root,
            &ArrayLoop {
                function: "array_any",
                initial: "false",
                negated: false,
                hit: |_, _| "true".to_string(),
                needs_key: false,
            },
        );
        true
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeArrayAny;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradeArrayAny, Version::new(8, 5), source, expected);
    }

    #[test]
    fn unrolls_an_assignment() {
        check(
            r#"<?php
function run(array $animals)
{
    $found = array_any($animals, fn($animal) => str_starts_with($animal, 'c'));
}"#,
            r#"<?php
function run(array $animals)
{
    $found = false;
    foreach ($animals as $animal) {
        if (str_starts_with($animal, 'c')) {
            $found = true;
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
    return array_any($animals, fn($animal, $key) => str_starts_with($animal, 'c') && $key > 0);
}"#,
            r#"<?php
function run(array $animals)
{
    $found = false;
    foreach ($animals as $key => $animal) {
        if (str_starts_with($animal, 'c') && $key > 0) {
            $found = true;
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
    $found = array_any($animals, fn($animal) => $count++ > 0);
}"#;
        check(source, source);
    }

    #[test]
    fn skips_a_result_variable_the_callback_reads() {
        let source = r#"<?php
function run(array $animals)
{
    $found = array_any($animals, fn($animal) => $animal === $found);
}"#;
        check(source, source);
    }

    #[test]
    fn skips_a_by_reference_parameter() {
        let source = r#"<?php
function run(array $animals)
{
    $found = array_any($animals, fn(&$animal) => $animal > 0);
}"#;
        check(source, source);
    }
}
