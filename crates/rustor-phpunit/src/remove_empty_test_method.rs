//! Drops a `test*` method with an empty body from a PHPUnit test case - it
//! asserts nothing and only inflates the test count.

use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect_mut, remove_statements, token_comments};
use rustor_base::rule::internal::phpunit::TestClasses;

/// Removes empty test methods.
#[derive(Default)]
pub struct RemoveEmptyTestMethod {
    class_registry: Option<Arc<Registry>>,
}

impl RemoveEmptyTestMethod {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for RemoveEmptyTestMethod {
    fn name(&self) -> &'static str {
        "remove-empty-test-method"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["test"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClass(class) = node
                && test_classes.is_test_case(class)
                && let Some(statements) = &mut class.stmts
            {
                remove_statements(arena, statements, &mut |statement| {
                    let remove = is_empty_test_method(statement);
                    changed |= remove;
                    remove
                });
            }
            true
        });
        changed
    }
}

fn is_empty_test_method(statement: &Node<'_>) -> bool {
    let Node::StmtClassMethod(method) = statement else {
        return false;
    };
    if !identifier_name(method.name.as_ref()).is_some_and(|name| name.starts_with("test")) {
        return false;
    }
    let Some(Node::StmtStmtList(body)) = &method.stmt else {
        return false;
    };
    if !body.stmts.as_deref().unwrap_or_default().is_empty() {
        return false;
    }
    // a comment in the body is a placeholder someone meant to fill
    token_comments(body.close_curly_bracket_tkn).is_empty()
}

#[cfg(test)]
mod tests {
    use super::RemoveEmptyTestMethod;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        let expected = if expected.is_empty() { source } else { expected };
        assert_rule(&RemoveEmptyTestMethod::default(), source, expected);
    }

    #[test]
    fn drops_an_empty_test_method_with_its_docblock() {
        check(
            r"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    /**
     * testGetTranslatedModelField method
     *
     * @return void
     */
    public function testGetTranslatedModelField()
    {
    }
}",
            r"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
}",
        );
    }

    #[test]
    fn keeps_the_following_methods_spacing() {
        check(
            r"<?php
class SomeTest extends TestCase
{
    public function testEmpty()
    {
    }

    public function testFull()
    {
        $this->assertTrue(true);
    }
}",
            r"<?php
class SomeTest extends TestCase
{
    public function testFull()
    {
        $this->assertTrue(true);
    }
}",
        );
    }

    #[test]
    fn skips_a_body_holding_a_comment() {
        check(
            r"<?php
class SomeTest extends TestCase
{
    public function testLater()
    {
        // todo
    }
}",
            "",
        );
    }

    #[test]
    fn skips_a_non_test_method() {
        check(
            r"<?php
class SomeTest extends TestCase
{
    public function setUp(): void
    {
    }
}",
            "",
        );
    }

    #[test]
    fn skips_a_class_that_is_not_a_test_case() {
        check(
            r"<?php
class SomeService
{
    public function testConnection()
    {
    }
}",
            "",
        );
    }
}
