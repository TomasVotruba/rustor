//! Turns `$this->expectException(Notice::class)` into
//! `$this->expectNotice()`, and the same for PHPUnit's deprecation, error and
//! warning classes.

use std::sync::Arc;

use php_parser::ast::Node;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::phpunit::{TestClasses, call_of};

/// Each error class, lowercased, with its explicit method. The `TestCase\`
/// names are the ones Rector matches, the `Error\` ones the classes PHPUnit
/// actually ships.
const REPLACEMENTS: [(&str, &str); 8] = [
    ("phpunit\\framework\\testcase\\notice", "expectNotice"),
    ("phpunit\\framework\\testcase\\deprecated", "expectDeprecation"),
    ("phpunit\\framework\\testcase\\error", "expectError"),
    ("phpunit\\framework\\testcase\\warning", "expectWarning"),
    ("phpunit\\framework\\error\\notice", "expectNotice"),
    ("phpunit\\framework\\error\\deprecated", "expectDeprecation"),
    ("phpunit\\framework\\error\\error", "expectError"),
    ("phpunit\\framework\\error\\warning", "expectWarning"),
];

/// Replaces expectException() of a PHP error class with its explicit method.
#[derive(Default)]
pub struct ExplicitPhpErrorApi {
    class_registry: Option<Arc<Registry>>,
}

impl ExplicitPhpErrorApi {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for ExplicitPhpErrorApi {
    fn name(&self) -> &'static str {
        "explicit-php-error-api"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        test_classes.inspect_assert_calls(context.arena, root, &mut |call| {
            if !call.is_name(&["expectException"]) {
                return;
            }
            let Some(arguments) = call.arguments() else {
                return;
            };
            let [Node::ExprClassConstFetch(fetch)] = arguments.as_slice() else {
                return;
            };
            if !identifier_name(fetch.r#const.as_ref()).is_some_and(|constant| constant.eq_ignore_ascii_case("class")) {
                return;
            }
            let resolved = fetch.class.as_ref().and_then(resolved_name).unwrap_or_default();
            let class_name = resolved.strip_prefix('\\').unwrap_or(resolved).to_lowercase();
            let Some((_, new_name)) = REPLACEMENTS.iter().find(|(error_class, _)| *error_class == class_name) else {
                return;
            };
            call.rename(new_name);
            changed = true;
            if let Some(parts) = call_of(call.node) {
                *parts.args = None;
                *parts.separator_tkns = None;
            }
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn replaces_the_error_classes_rector_matches() {
        assert_rule(
            &ExplicitPhpErrorApi::default(),
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $this->expectException(\PHPUnit\Framework\TestCase\Notice::class);
        $this->expectException(\PHPUnit\Framework\TestCase\Deprecated::class);
    }
}"#,
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $this->expectNotice();
        $this->expectDeprecation();
    }
}"#,
        );
    }

    #[test]
    fn replaces_the_imported_error_classes_phpunit_ships() {
        assert_rule(
            &ExplicitPhpErrorApi::default(),
            r#"<?php
use PHPUnit\Framework\Error\Warning;
use PHPUnit\Framework\Error\Error;
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $this->expectException(Warning::class);
        self::expectException(Error::class);
    }
}"#,
            r#"<?php
use PHPUnit\Framework\Error\Warning;
use PHPUnit\Framework\Error\Error;
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $this->expectWarning();
        self::expectError();
    }
}"#,
        );
    }

    #[test]
    fn leaves_another_exception_untouched() {
        assert_rule(
            &ExplicitPhpErrorApi::default(),
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $this->expectException(\RuntimeException::class);
        $this->expectException(Notice::class);
    }
}"#,
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $this->expectException(\RuntimeException::class);
        $this->expectException(Notice::class);
    }
}"#,
        );
    }
}
