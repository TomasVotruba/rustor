//! Turns `$this->getMockBuilder(Foo::class)->disableOriginalConstructor()->getMock()`
//! into `$this->createMock(Foo::class)` in a PHPUnit test case. Only the builder
//! methods createMock() applies anyway may sit between the two calls, and the class must exist, as createMock()
//! fails on an unknown one.

use std::sync::Arc;

use php_parser::ast::{ExprMethodCall, Node};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall::plain_string;
use rustor_base::rule::internal::localcallee::is_this;
use rustor_base::rule::internal::nativeclass;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::phpunit::{TestClasses, call_positional_arguments, inspect_body_mut, rename_call};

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
    signatures: Option<Arc<Collector>>,
}

impl GetMockBuilderToCreateMock {
    /// Knows the classes of the project and its vendor.
    pub fn with_collector(signatures: Arc<Collector>) -> Self {
        GetMockBuilderToCreateMock {
            signatures: Some(signatures),
            ..Self::default()
        }
    }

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
                if !is_builder_chain(node) || !mocks_existing_class(node, self.signatures.as_deref()) {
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

/// Whether the class the `getMockBuilder()` call of a chain [`is_builder_chain`] accepted mocks, by `Foo::class` or
/// a string, exists.
fn mocks_existing_class(node: &Node<'_>, signatures: Option<&Collector>) -> bool {
    let Node::ExprMethodCall(call) = node else {
        return false;
    };
    let mut current = call.var.as_ref();
    while let Some(Node::ExprMethodCall(typed)) = current {
        if !is_named(typed.method.as_ref(), &USELESS_METHOD_NAMES) {
            break;
        }
        current = typed.var.as_ref();
    }
    let Some(builder) = current else {
        return false;
    };
    let Some(argument) = call_positional_arguments(builder)
        .and_then(|arguments| arguments.first().and_then(|argument| argument.expr.as_ref()))
    else {
        return false;
    };
    let class_name = match argument {
        Node::ExprClassConstFetch(fetch)
            if matches!(&fetch.r#const, Some(Node::Identifier(constant))
                if text(constant.value).eq_ignore_ascii_case("class")) =>
        {
            fetch.class.as_ref().and_then(resolved_name)
        }
        _ => plain_string(argument),
    };
    class_name
        .is_some_and(|name| nativeclass::exists(name) || signatures.is_some_and(|signatures| signatures.declares(name)))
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
    use std::sync::Arc;

    use super::GetMockBuilderToCreateMock;
    use rustor_base::classsignature::Collector;
    use rustor_base::testing::assert_rule;

    /// The rule, knowing the mocked `SomeClass`.
    fn rule() -> GetMockBuilderToCreateMock {
        let mut signatures = Collector::new();
        rustor_base::testing::with_root("<?php class SomeClass {}", |_, root| signatures.collect(root));
        GetMockBuilderToCreateMock::with_collector(Arc::new(signatures))
    }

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
            &rule(),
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
            &rule(),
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
            &rule(),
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
            &rule(),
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
            &rule(),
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

    #[test]
    fn skip_unknown_class() {
        let source = r#"<?php

final class SkipUnknownClass extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $employeeMock = $this->getMockBuilder(\Employee::class)
            ->disableOriginalConstructor()
            ->getMock();

        $cartMock = $this->getMockBuilder('Cart')->getMock();
    }
}"#;
        assert_rule(&rule(), source, source);
    }
}
