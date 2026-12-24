//! Adds `->expects($this->atLeast(N))` to a mock whose `willReturnMap()` lists
//! N entries and sets no expectation, so a map nobody reads fails the test.
//! Only test methods are touched - setUp() and helpers may build mocks a test
//! never calls - and only a receiver proven a MockObject, never a Stub.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{ExprMethodCall, IntoNode, Node, ScalarLnumber, StmtClass, StmtClassMethod};
use php_parser::token::TokenId;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::phpunit::{TestClasses, is_mock_object, is_test_method, new_this_call};
use rustor_base::rule::internal::tokens;

/// Decorates willReturnMap() mocks with an atLeast() expectation.
#[derive(Default)]
pub struct DecorateWillReturnMapWithExpectsMock {
    class_registry: Option<Arc<Registry>>,
}

impl DecorateWillReturnMapWithExpectsMock {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for DecorateWillReturnMapWithExpectsMock {
    fn name(&self) -> &'static str {
        "decorate-will-return-map-with-expects-mock"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["willreturnmap"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let mut counts: HashMap<*const ExprMethodCall<'_>, usize> = HashMap::new();
        inspect(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            if !test_classes.is_test_case(class) {
                return true;
            }
            for statement in class.stmts.iter().flatten() {
                let Node::StmtClassMethod(method) = statement else {
                    continue;
                };
                let Some(body) = &method.stmt else {
                    continue;
                };
                if !is_test_method(method)
                    || identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("setUp"))
                {
                    continue;
                }
                inspect(body, &mut |child| {
                    if let Node::StmtExpression(expression) = child
                        && let Some((topmost, count)) = decoration(expression.expr.as_ref(), method, class)
                    {
                        counts.insert(topmost as *const _, count);
                    }
                    true
                });
            }
            true
        });
        if counts.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            let Node::ExprMethodCall(call) = node else {
                return true;
            };
            let Some(&count) = counts.get(&(&**call as *const ExprMethodCall<'_>)) else {
                return true;
            };
            let number = tokens::token(arena, TokenId::T_LNUMBER, &count.to_string());
            let number = ScalarLnumber {
                number_tkn: Some(number),
                value: number.value,
                ..Default::default()
            }
            .node(arena);
            let at_least = new_this_call(arena, "atLeast", vec![number]);
            let mut expects = new_this_call(arena, "expects", vec![at_least]);
            if let Node::ExprMethodCall(expects) = &mut expects {
                expects.var = call.var.take();
            }
            call.var = Some(expects);
            true
        });
        true
    }
}

/// The topmost call of a `willReturnMap([...])` chain lacking expects() on a
/// mock, with the number of map entries.
fn decoration<'t, 'a>(
    expr: Option<&'t Node<'a>>,
    method: &StmtClassMethod<'a>,
    class: &StmtClass<'a>,
) -> Option<(&'t ExprMethodCall<'a>, usize)> {
    let Some(Node::ExprMethodCall(call)) = expr else {
        return None;
    };
    if !identifier_name(call.method.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("willReturnMap")) {
        return None;
    }
    let Some(Node::Argument(argument)) = call.args.as_deref().unwrap_or_default().first() else {
        return None;
    };
    if argument.name.is_some() || argument.variadic_tkn.is_some() || argument.placeholder_tkn.is_some() {
        return None;
    }
    let Some(Node::ExprArray(array)) = &argument.expr else {
        return None;
    };
    let mut topmost: &ExprMethodCall<'a> = call;
    while let Some(Node::ExprMethodCall(inner)) = &topmost.var {
        topmost = inner;
    }
    if identifier_name(topmost.method.as_ref()).is_none_or(|name| name.eq_ignore_ascii_case("expects")) {
        return None;
    }
    if !topmost
        .var
        .as_ref()
        .is_some_and(|var| is_mock_object(var, method, class))
    {
        return None;
    }
    let count = array
        .items
        .iter()
        .flatten()
        .filter(|item| matches!(item, Node::ExprArrayItem(item) if item.val.is_some()))
        .count();
    Some((topmost, count))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn decorates_a_local_mock() {
        assert_rule(
            &DecorateWillReturnMapWithExpectsMock::default(),
            r#"<?php
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $someMock = $this->createMock(\stdClass::class);
        $someMock->method('some')->willReturnMap([1, 2]);
    }
}"#,
            r#"<?php
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $someMock = $this->createMock(\stdClass::class);
        $someMock->expects($this->atLeast(2))->method('some')->willReturnMap([1, 2]);
    }
}"#,
        );
    }

    #[test]
    fn decorates_a_property_typed_as_a_mock() {
        assert_rule(
            &DecorateWillReturnMapWithExpectsMock::default(),
            r#"<?php
use PHPUnit\Framework\MockObject\MockObject;
final class SomeTest extends TestCase
{
    private Service&MockObject $service;

    #[\PHPUnit\Framework\Attributes\Test]
    public function itMaps()
    {
        $this->service
            ->method('run')
            ->willReturnMap([
                ['a', 1],
                ['b', 2],
                ['c', 3],
            ]);
    }
}"#,
            r#"<?php
use PHPUnit\Framework\MockObject\MockObject;
final class SomeTest extends TestCase
{
    private Service&MockObject $service;

    #[\PHPUnit\Framework\Attributes\Test]
    public function itMaps()
    {
        $this->service->expects($this->atLeast(3))
            ->method('run')
            ->willReturnMap([
                ['a', 1],
                ['b', 2],
                ['c', 3],
            ]);
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_mock_with_an_expectation() {
        assert_rule(
            &DecorateWillReturnMapWithExpectsMock::default(),
            r#"<?php
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $someMock = $this->createMock(\stdClass::class);
        $someMock
            ->expects($this->exactly(2))
            ->method('some')->willReturnMap([1, 2]);
    }
}"#,
            r#"<?php
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $someMock = $this->createMock(\stdClass::class);
        $someMock
            ->expects($this->exactly(2))
            ->method('some')->willReturnMap([1, 2]);
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_stub() {
        assert_rule(
            &DecorateWillReturnMapWithExpectsMock::default(),
            r#"<?php
use PHPUnit\Framework\MockObject\Stub;
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    private Service&Stub $service;

    public function test()
    {
        $stub = $this->createStub(Service::class);
        $stub->method('some')->willReturnMap([1, 2]);
        $this->service->method('execute')->willReturnMap([1, 2]);
    }
}"#,
            r#"<?php
use PHPUnit\Framework\MockObject\Stub;
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    private Service&Stub $service;

    public function test()
    {
        $stub = $this->createStub(Service::class);
        $stub->method('some')->willReturnMap([1, 2]);
        $this->service->method('execute')->willReturnMap([1, 2]);
    }
}"#,
        );
    }

    #[test]
    fn keeps_setup_and_helpers() {
        assert_rule(
            &DecorateWillReturnMapWithExpectsMock::default(),
            r#"<?php
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    protected function setUp(): void
    {
        $someMock = $this->createMock(\stdClass::class);
        $someMock->method('some')->willReturnMap([1, 2]);
    }

    private function createSomeMock()
    {
        $someMock = $this->createMock(\stdClass::class);
        $someMock->method('some')->willReturnMap([1, 2]);
        return $someMock;
    }
}"#,
            r#"<?php
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    protected function setUp(): void
    {
        $someMock = $this->createMock(\stdClass::class);
        $someMock->method('some')->willReturnMap([1, 2]);
    }

    private function createSomeMock()
    {
        $someMock = $this->createMock(\stdClass::class);
        $someMock->method('some')->willReturnMap([1, 2]);
        return $someMock;
    }
}"#,
        );
    }
}
