//! Turns `$this->getMockBuilder(Foo::class)->disableOriginalConstructor()->getMock()`
//! into `$this->createMock(Foo::class)` in a PHPUnit test case. Only the builder
//! methods createMock() applies anyway may sit between the two calls.

use std::sync::Arc;

use php_parser::ast::{ExprMethodCall, Node};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::localcallee::is_this;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::phpunit::{TestClasses, inspect_body_mut, rename_call};

const USELESS_METHOD_NAMES: [&str; 4] = [
    "disableOriginalConstructor",
    "disableOriginalClone",
    "disableArgumentCloning",
    "disallowMockingUnknownTypes",
];

/// Port of Rector's GetMockBuilderGetMockToCreateMockRector.
#[derive(Default)]
pub struct GetMockBuilderToCreateMock {
    class_registry: Option<Arc<Registry>>,
}

impl GetMockBuilderToCreateMock {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for GetMockBuilderToCreateMock {
    fn name(&self) -> &'static str {
        "get-mock-builder-to-create-mock"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["getmockbuilder"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let arena = context.arena;
        let mut changed = false;
        test_classes.each_mut(root, &mut |class| {
            let Node::StmtClass(class) = class else {
                return;
            };
            inspect_body_mut(class, &mut |node| {
                if !is_builder_chain(node) {
                    return true;
                }
                changed = true;
                if let Some(mut builder) = take_builder(node) {
                    rename_call(arena, &mut builder, "createMock");
                    *node = builder;
                }
                true
            });
        });
        changed
    }
}

/// Whether the node is a `->getMock()` call ending a `$this->getMockBuilder()`
/// chain, past the builder methods createMock() applies anyway.
fn is_builder_chain(node: &Node<'_>) -> bool {
    let Node::ExprMethodCall(call) = node else {
        return false;
    };
    if !is_named(call.method.as_ref(), &["getMock"]) {
        return false;
    }
    let Some(Node::ExprMethodCall(current)) = call.var.as_ref() else {
        return false;
    };
    let mut current: &ExprMethodCall<'_> = current;
    while is_named(current.method.as_ref(), &USELESS_METHOD_NAMES) {
        let Some(Node::ExprMethodCall(next)) = current.var.as_ref() else {
            return false;
        };
        current = &**next;
    }
    is_this(current.var.as_ref()) && is_named(current.method.as_ref(), &["getMockBuilder"])
}

/// Takes the `getMockBuilder()` call out of a chain [`is_builder_chain`] accepted.
fn take_builder<'a>(node: &mut Node<'a>) -> Option<Node<'a>> {
    let Node::ExprMethodCall(call) = node else {
        return None;
    };
    let mut current = call.var.take()?;
    loop {
        let Node::ExprMethodCall(typed) = &mut current else {
            return None;
        };
        if !is_named(typed.method.as_ref(), &USELESS_METHOD_NAMES) {
            return Some(current);
        }
        current = typed.var.take()?;
    }
}

fn is_named(method: Option<&Node<'_>>, names: &[&str]) -> bool {
    identifier_name(method).is_some_and(|name| names.iter().any(|candidate| name.eq_ignore_ascii_case(candidate)))
}

#[cfg(test)]
mod tests {
    use super::GetMockBuilderToCreateMock;
    use rustor_base::testing::assert_rule;

    #[test]
    fn fixture() {
        let source = r#"<?php

class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $applicationMock = $this->getMockBuilder('SomeClass')
            ->disableOriginalConstructor()
            ->disableOriginalClone()
            ->disableArgumentCloning()
            ->disallowMockingUnknownTypes()
            ->getMock();
    }
}"#;
        assert_rule(
            &GetMockBuilderToCreateMock::default(),
            source,
            r#"<?php

class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $applicationMock = $this->createMock('SomeClass');
    }
}"#,
        );
    }

    #[test]
    fn get_mock_only() {
        let source = r#"<?php

class GetMockOnly extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $applicationMock = $this->getMockBuilder('SomeClass')
            ->getMock();
    }
}"#;
        assert_rule(
            &GetMockBuilderToCreateMock::default(),
            source,
            r#"<?php

class GetMockOnly extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $applicationMock = $this->createMock('SomeClass');
    }
}"#,
        );
    }

    #[test]
    fn skip_no_instanceof_testcase() {
        let source = r#"<?php

class MockFactory
{
    public function __construct(protected \PHPUnit\Framework\TestCase $testCase)
    {
    }

    public function create(string $className): \PHPUnit\Framework\MockObject\MockObject
    {
        return $this->getMockBuilder($className)->getMock();
    }

    protected function getMockBuilder(string $className): \PHPUnit\Framework\MockObject\MockBuilder
    {
        return new \PHPUnit\Framework\MockObject\MockBuilder($this->testCase, $className);
    }
}"#;
        assert_rule(
            &GetMockBuilderToCreateMock::default(),
            source,
            r#"<?php

class MockFactory
{
    public function __construct(protected \PHPUnit\Framework\TestCase $testCase)
    {
    }

    public function create(string $className): \PHPUnit\Framework\MockObject\MockObject
    {
        return $this->getMockBuilder($className)->getMock();
    }

    protected function getMockBuilder(string $className): \PHPUnit\Framework\MockObject\MockBuilder
    {
        return new \PHPUnit\Framework\MockObject\MockBuilder($this->testCase, $className);
    }
}"#,
        );
    }

    #[test]
    fn skip_outside_call() {
        let source = r#"<?php

class SkipOutsideCall
{
    public function test(\PHPUnit\Framework\TestCase $testCase)
    {
        $mockedObject = $testCase->getMockBuilder('someType')
            ->disableOriginalConstructor()
            ->getMock();
    }
}"#;
        assert_rule(
            &GetMockBuilderToCreateMock::default(),
            source,
            r#"<?php

class SkipOutsideCall
{
    public function test(\PHPUnit\Framework\TestCase $testCase)
    {
        $mockedObject = $testCase->getMockBuilder('someType')
            ->disableOriginalConstructor()
            ->getMock();
    }
}"#,
        );
    }

    #[test]
    fn skip_set_methods() {
        let source = r#"<?php

final class SkipSetMethods extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $applicationMock = $this->getMockBuilder('SomeClass')
            ->disableOriginalConstructor()
            ->setMethods(['addViolation'])
            ->getMock();
    }
}"#;
        assert_rule(
            &GetMockBuilderToCreateMock::default(),
            source,
            r#"<?php

final class SkipSetMethods extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $applicationMock = $this->getMockBuilder('SomeClass')
            ->disableOriginalConstructor()
            ->setMethods(['addViolation'])
            ->getMock();
    }
}"#,
        );
    }
}
