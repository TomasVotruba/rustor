//! Adds a `void` return type to a PHPUnit test method that never returns a
//! value and is not a generator. Requires PHP 7.1+.
//!
//! Ported from Rector's AddTestsVoidReturnTypeWhereNoReturnRector: a public
//! method of a test case, named `test*`, marked `#[Test]` or tagged `@test`.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Node, StmtClassMethod};
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::methodnever::body_statements;
use rustor_base::rule::internal::methodreturn::add_type;
use rustor_base::rule::internal::methodvoid::returns_value_or_yields;
use rustor_base::rule::internal::nodeutil::has_modifier;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::phpunit::{TestClasses, is_test_method};

/// Types test methods returning no value `void`.
#[derive(Default)]
pub struct AddTestsVoidReturnTypeWhereNoReturn {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
}

impl AddTestsVoidReturnTypeWhereNoReturn {
    pub fn new(php_version: Option<Version>) -> Self {
        AddTestsVoidReturnTypeWhereNoReturn {
            php_version,
            class_registry: None,
        }
    }

    /// Resolves the test case ancestry against project-wide data.
    pub fn with_registry(php_version: Option<Version>, class_registry: Arc<Registry>) -> Self {
        AddTestsVoidReturnTypeWhereNoReturn {
            php_version,
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for AddTestsVoidReturnTypeWhereNoReturn {
    fn name(&self) -> &'static str {
        "add-tests-void-return-type-where-no-return"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 1)))
        {
            return false;
        }
        let mut methods = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let test_classes = TestClasses::with_class_registry(tree, self.class_registry.as_deref());
            inspect(tree, &mut |node| {
                if let Node::StmtClass(class) = node
                    && test_classes.is_test_case(class)
                {
                    for statement in class.stmts.as_deref().unwrap_or_default() {
                        if let Node::StmtClassMethod(method) = statement
                            && is_typeable(method)
                        {
                            methods.insert(std::ptr::from_ref(&**method));
                        }
                    }
                }
                true
            });
        }
        if methods.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            if let Node::StmtClassMethod(method) = node
                && methods.contains(&std::ptr::from_ref(&**method))
            {
                add_type(context.arena, method, "void");
            }
            true
        });
        true
    }
}

fn is_typeable(method: &StmtClassMethod<'_>) -> bool {
    let Some(body) = &method.stmt else {
        return false;
    };
    method.return_type.is_none()
        && is_test_method(method)
        && !has_modifier(method, "abstract")
        && !returns_value_or_yields(body_statements(body))
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::AddTestsVoidReturnTypeWhereNoReturn;
    use rustor_base::testing::assert_rule;

    #[test]
    fn applies() {
        let cases = [
            // types a test method with no return
            (
                r#"<?php
use PHPUnit\Framework\TestCase;

class SomeClass extends TestCase
{
    public function testSomething()
    {
    }
}"#,
                r#"<?php
use PHPUnit\Framework\TestCase;

class SomeClass extends TestCase
{
    public function testSomething(): void
    {
    }
}"#,
            ),
            // types methods marked as tests by attribute or tag, and a bare return
            (
                r#"<?php
use PHPUnit\Framework\Attributes\Test;
use PHPUnit\Framework\TestCase;

class SomeTest extends TestCase
{
    #[Test]
    public function itWorks()
    {
        $this->assertTrue(true);
    }

    /**
     * @test
     */
    public function itWorksToo()
    {
        if ($this->skip) {
            return;
        }
        $this->assertTrue(true);
    }
}"#,
                r#"<?php
use PHPUnit\Framework\Attributes\Test;
use PHPUnit\Framework\TestCase;

class SomeTest extends TestCase
{
    #[Test]
    public function itWorks(): void
    {
        $this->assertTrue(true);
    }

    /**
     * @test
     */
    public function itWorksToo(): void
    {
        if ($this->skip) {
            return;
        }
        $this->assertTrue(true);
    }
}"#,
            ),
            // types a test method whose closure returns a value
            (
                r#"<?php
use PHPUnit\Framework\TestCase;

class SomeTest extends TestCase
{
    public function testMap()
    {
        $this->assertSame([2], array_map(fn ($x) => $x * 2, [1]));
        $this->assertSame([2], array_map(function ($x) { return $x * 2; }, [1]));
    }
}"#,
                r#"<?php
use PHPUnit\Framework\TestCase;

class SomeTest extends TestCase
{
    public function testMap(): void
    {
        $this->assertSame([2], array_map(fn ($x) => $x * 2, [1]));
        $this->assertSame([2], array_map(function ($x) { return $x * 2; }, [1]));
    }
}"#,
            ),
        ];
        for (input, expected) in cases {
            assert_rule(&AddTestsVoidReturnTypeWhereNoReturn::default(), input, expected);
        }
    }

    #[test]
    fn skips() {
        let cases = [
            // a protected test method
            r#"<?php
use PHPUnit\Framework\TestCase;

class SkipNoPublic extends TestCase
{
    protected function testSomething()
    {
    }
}"#,
            // not a test case
            r#"<?php
class SkipNoTestCase
{
    public function testSomething()
    {
    }
}"#,
            // a data provider and a helper are no tests
            r#"<?php
use PHPUnit\Framework\TestCase;

class SkipNoTest extends TestCase
{
    public function provideData()
    {
    }

    public function createUser()
    {
        $this->user = new User();
    }
}"#,
            // returns a value, yields, typed or abstract
            r#"<?php
use PHPUnit\Framework\TestCase;

abstract class SkipReturns extends TestCase
{
    public function testValue()
    {
        return 5;
    }

    public function testYield()
    {
        yield 5;
    }

    public function testTyped(): ?int
    {
        return null;
    }

    abstract public function testAbstract();
}"#,
        ];
        for input in cases {
            assert_rule(&AddTestsVoidReturnTypeWhereNoReturn::default(), input, input);
        }
    }

    #[test]
    fn skips_below_php_71() {
        let input = r#"<?php
use PHPUnit\Framework\TestCase;

class SomeTest extends TestCase
{
    public function testSomething()
    {
    }
}"#;
        let rule = AddTestsVoidReturnTypeWhereNoReturn::new(Some(Version::new(7, 0)));
        assert_rule(&rule, input, input);
    }
}
