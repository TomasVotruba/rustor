//! Unrolls the PHP 8.4 `array_all()` call into the foreach loop older versions run.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::{ArrayLoop, global_call, rewrite_array_loops};
use rustor_base::rule::internal::nodewalk::inspect;

/// Replaces `$found = array_all($items, fn($item) => ...)` with a loop setting it to false at the first item
/// failing the callback.
pub struct DowngradeArrayAll;

impl Rule for DowngradeArrayAll {
    fn name(&self) -> &'static str {
        "downgrade-array-all"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["array_all"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut has_call = false;
        inspect(root, &mut |node| {
            has_call |= global_call(node, &["array_all"]).is_some();
            !has_call
        });
        if !has_call {
            return false;
        }
        rewrite_array_loops(
            context.arena,
            root,
            &ArrayLoop {
                function: "array_all",
                initial: "true",
                negated: true,
                hit: |_, _| "false".to_string(),
                needs_key: false,
            },
        );
        true
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeArrayAll;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradeArrayAll, Version::new(8, 5), source, expected);
    }

    #[test]
    fn unrolls_an_assignment() {
        check(
            r#"<?php
class Fixture
{
    public function run(array $animals)
    {
        $found = array_all($animals, fn($animal) => str_starts_with($animal, 'c'));
    }
}"#,
            r#"<?php
class Fixture
{
    public function run(array $animals)
    {
        $found = true;
        foreach ($animals as $animal) {
            if (!str_starts_with($animal, 'c')) {
                $found = false;
                break;
            }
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
    return array_all($animals, fn($animal, $key) => str_starts_with($animal, 'c') && $key > 0);
}"#,
            r#"<?php
function run(array $animals)
{
    $found = true;
    foreach ($animals as $key => $animal) {
        if (!(str_starts_with($animal, 'c') && $key > 0)) {
            $found = false;
            break;
        }
    }
    return $found;
}"#,
        );
    }

    #[test]
    fn numbers_the_result_variable_when_the_name_is_taken() {
        check(
            r#"<?php
function run(array $animals, $found)
{
    return array_all($animals, fn($animal) => $animal !== $found);
}"#,
            r#"<?php
function run(array $animals, $found)
{
    $found2 = true;
    foreach ($animals as $animal) {
        if (!($animal !== $found)) {
            $found2 = false;
            break;
        }
    }
    return $found2;
}"#,
        );
    }

    #[test]
    fn skips_a_parameter_that_would_overwrite_a_variable_of_the_scope() {
        let source = r#"<?php
function run(array $animals, $animal)
{
    $found = array_all($animals, fn($animal) => $animal > 0);
    return $animal;
}"#;
        check(source, source);
    }

    #[test]
    fn skips_a_callback_that_is_not_an_arrow_function() {
        let source = r#"<?php
function run(array $animals)
{
    $found = array_all($animals, 'is_string');
}"#;
        check(source, source);
    }

    #[test]
    fn skips_a_call_used_inside_another_expression() {
        let source = r#"<?php
function run(array $animals)
{
    echo array_all($animals, fn($animal) => $animal > 0);
}"#;
        check(source, source);
    }
}
