//! Turns `$value ?? $this->createMock(...)`, a fallback passed as an argument
//! or listed in an array, into createStub(): the fallback carries no
//! expectations (PHPUnit 12).

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{ExprMethodCall, Node};

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classmember;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::phpunit::{
    MockUsage, TestClasses, class_has_expects_call, create_mock_call, is_test_method, rename_call,
};

/// Renames a createMock() fallback in a coalesce argument or array item.
#[derive(Default)]
pub struct CreateStubInCoalesceArg {
    signatures: Option<Arc<Collector>>,
    class_registry: Option<Arc<Registry>>,
}

impl CreateStubInCoalesceArg {
    pub fn new() -> Self {
        Self::default()
    }

    /// Also resolves callees other files declare.
    pub fn with_signatures(signatures: Arc<Collector>) -> Self {
        Self {
            signatures: Some(signatures),
            class_registry: None,
        }
    }

    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for CreateStubInCoalesceArg {
    fn name(&self) -> &'static str {
        "create-stub-in-coalesce-arg"
    }

    /// Renames the fallback when the callee is found - in the file, or for a
    /// named class or a local `new` of one, among the project signatures - and
    /// its parameter takes no MockObject; an array item is renamed only in a
    /// test method of a class that configures no mock with expects(), since the
    /// array may be iterated or handed on to do so.
    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut renamed = HashSet::new();
        let tree: &Node<'a> = root;
        let test_classes = TestClasses::with_class_registry(tree, self.class_registry.as_deref());
        test_classes.each(tree, &mut |class| {
            let usage = MockUsage::new(class, tree)
                .with_test_case(true)
                .with_signatures(self.signatures.as_deref());
            let has_expects = class_has_expects_call(class);
            for method in classmember::methods(class) {
                let renames_items = !has_expects && is_test_method(method);
                let Some(body) = &method.stmt else {
                    continue;
                };
                inspect(body, &mut |node| {
                    match node {
                        Node::ExprMethodCall(_) | Node::ExprStaticCall(_) | Node::ExprNew(_) => {
                            rename_arguments(&usage, node, &mut renamed);
                        }
                        Node::ExprArrayItem(item) if renames_items => {
                            if let Some(create_mock) = item.val.as_ref().and_then(coalesce_create_mock) {
                                renamed.insert(address(create_mock));
                            }
                        }
                        _ => {}
                    }
                    true
                });
            }
        });
        if renamed.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            if matches!(node, Node::ExprMethodCall(call) if renamed.contains(&address(call))) {
                rename_call(context.arena, node, "createStub");
            }
            true
        });
        true
    }
}

fn rename_arguments(usage: &MockUsage<'_, '_>, call: &Node<'_>, renamed: &mut HashSet<usize>) {
    let arguments = match call {
        Node::ExprMethodCall(typed) => typed.args.as_deref(),
        Node::ExprStaticCall(typed) => typed.args.as_deref(),
        Node::ExprNew(typed) => typed.args.as_deref(),
        _ => None,
    };
    for (argument_index, argument) in arguments.unwrap_or_default().iter().enumerate() {
        let Node::Argument(argument) = argument else {
            continue;
        };
        let Some(create_mock) = argument.expr.as_ref().and_then(coalesce_create_mock) else {
            continue;
        };
        if usage.argument_needs_mock(call, argument_index) != Some(false) {
            continue;
        }
        renamed.insert(address(create_mock));
    }
}

fn coalesce_create_mock<'t, 'a>(expr: &'t Node<'a>) -> Option<&'t ExprMethodCall<'a>> {
    let Node::ExprBinaryCoalesce(coalesce) = expr else {
        return None;
    };
    create_mock_call(coalesce.right.as_ref()?)
}

fn address(call: &ExprMethodCall<'_>) -> usize {
    std::ptr::from_ref(call) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn renames_a_fallback_listed_in_an_array() {
        assert_rule(
            &CreateStubInCoalesceArg::new(),
            r#"<?php
use PHPUnit\Framework\TestCase;

final class HandleArrayItem extends TestCase
{
    public function testThat()
    {
        $items = [
            $value ?? $this->createMock(\stdClass::class),
            $value ?? $this->createMock(\stdClass::class),
        ];
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;

final class HandleArrayItem extends TestCase
{
    public function testThat()
    {
        $items = [
            $value ?? $this->createStub(\stdClass::class),
            $value ?? $this->createStub(\stdClass::class),
        ];
    }
}"#,
        );
    }

    #[test]
    fn renames_a_fallback_passed_to_an_untyped_parameter_of_the_test_class() {
        assert_rule(
            &CreateStubInCoalesceArg::new(),
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    public function test()
    {
        $this->someMethod($value ?? $this->createMock(SomeClass::class));
    }

    private function someMethod($someClass)
    {
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    public function test()
    {
        $this->someMethod($value ?? $this->createStub(SomeClass::class));
    }

    private function someMethod($someClass)
    {
    }
}"#,
        );
    }

    #[test]
    fn skips_a_fallback_assigned_to_a_variable() {
        assert_rule(
            &CreateStubInCoalesceArg::new(),
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SkipInAssign extends TestCase
{
    public function testThat()
    {
        $result = $value ?? $this->createMock(\stdClass::class);
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SkipInAssign extends TestCase
{
    public function testThat()
    {
        $result = $value ?? $this->createMock(\stdClass::class);
    }
}"#,
        );
    }

    #[test]
    fn skips_a_fallback_passed_to_a_mockobject_parameter() {
        assert_rule(
            &CreateStubInCoalesceArg::new(),
            r#"<?php
use PHPUnit\Framework\MockObject\MockObject;
use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    public function test()
    {
        $this->someMethod($value ?? $this->createMock(SomeClass::class));
    }

    private function someMethod(MockObject $someClass)
    {
    }
}"#,
            r#"<?php
use PHPUnit\Framework\MockObject\MockObject;
use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    public function test()
    {
        $this->someMethod($value ?? $this->createMock(SomeClass::class));
    }

    private function someMethod(MockObject $someClass)
    {
    }
}"#,
        );
    }

    #[test]
    fn skips_a_fallback_passed_to_a_method_it_cannot_resolve() {
        assert_rule(
            &CreateStubInCoalesceArg::new(),
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SomeFileWithMocks extends TestCase
{
    public function testThat()
    {
        $anyClass->run($value ?? $this->createMock(\stdClass::class));
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SomeFileWithMocks extends TestCase
{
    public function testThat()
    {
        $anyClass->run($value ?? $this->createMock(\stdClass::class));
    }
}"#,
        );
    }

    #[test]
    fn skips_an_array_item_when_the_method_configures_mocks_with_expects() {
        assert_rule(
            &CreateStubInCoalesceArg::new(),
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    public function testThat()
    {
        $items = [$value ?? $this->createMock(\stdClass::class)];
        foreach ($items as $item) {
            $item->expects($this->once())->method('run');
        }
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    public function testThat()
    {
        $items = [$value ?? $this->createMock(\stdClass::class)];
        foreach ($items as $item) {
            $item->expects($this->once())->method('run');
        }
    }
}"#,
        );
    }

    #[test]
    fn skips_a_class_that_is_no_test_case() {
        assert_rule(
            &CreateStubInCoalesceArg::new(),
            r#"<?php
final class SomeClass
{
    public function run()
    {
        $items = [$value ?? $this->createMock(\stdClass::class)];
    }
}"#,
            r#"<?php
final class SomeClass
{
    public function run()
    {
        $items = [$value ?? $this->createMock(\stdClass::class)];
    }
}"#,
        );
    }

    #[test]
    fn renames_a_fallback_passed_to_a_method_the_class_does_not_have() {
        assert_rule(
            &CreateStubInCoalesceArg::with_signatures(Arc::new(Collector::new())),
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    public function testThat()
    {
        $anyClass = new \stdClass();
        $anyClass->run($value ?? $this->createMock(\stdClass::class));
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    public function testThat()
    {
        $anyClass = new \stdClass();
        $anyClass->run($value ?? $this->createStub(\stdClass::class));
    }
}"#,
        );
    }
}
