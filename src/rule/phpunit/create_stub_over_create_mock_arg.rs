//! Turns a `$this->createMock(...)` that is never configured into
//! createStub() (PHPUnit 12): one passed straight as an argument, listed in an
//! array, or assigned to a variable nothing mocks with.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{ExprMethodCall, Node, StmtClassMethod};

use crate::classsignature::Collector;
use crate::rector::{FileContext, Rule};
use crate::rule::internal::classmember::methods;
use crate::rule::internal::nodeutil::text;
use crate::rule::internal::nodewalk::{inspect, inspect_mut};
use crate::rule::internal::phpunit::{
    MockUsage, class_has_expects_call, create_mock_call, each_test_case, is_test_method, rename_call, variable_name,
};

/// Renames unconfigured createMock() calls in a test class to createStub().
#[derive(Default)]
pub struct CreateStubOverCreateMockArg {
    signatures: Option<Arc<Collector>>,
}

impl CreateStubOverCreateMockArg {
    pub fn new() -> Self {
        Self::default()
    }

    /// Also resolves callees other files declare.
    pub fn with_collector(signatures: Arc<Collector>) -> Self {
        Self {
            signatures: Some(signatures),
        }
    }
}

type Renames = HashSet<*const ExprMethodCall<'static>>;

impl Rule for CreateStubOverCreateMockArg {
    fn name(&self) -> &'static str {
        "create-stub-over-create-mock-arg"
    }

    /// Renames a createMock() argument when the callee is found and its
    /// parameter takes no MockObject - unless the callee is a method of the
    /// test itself while the class configures a mock with expects(); an array
    /// item only in a test method of a class that configures no mock with
    /// expects(); and a test method's `$mock = $this->createMock(...)` when the
    /// variable is never called on, passed on to a MockObject or unknown
    /// parameter, nor aliased while mocks are configured.
    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) {
        let mut renames = Renames::new();
        let tree: &Node<'a> = root;
        each_test_case(tree, &mut |class| {
            let usage = MockUsage::new(class, tree).with_signatures(self.signatures.as_deref());
            let has_expects = class_has_expects_call(class);
            for method in methods(class) {
                let is_test = is_test_method(method);
                let Some(body) = &method.stmt else {
                    continue;
                };
                inspect(body, &mut |node| {
                    match node {
                        // an anonymous class has its own createMock(), if any
                        Node::StmtClass(_) => return false,
                        Node::ExprMethodCall(call) => {
                            if !has_expects || !is_own_call(call.var.as_ref()) {
                                rename_arguments(&usage, node, call.args.as_deref(), &mut renames);
                            }
                        }
                        Node::ExprStaticCall(call) => {
                            if !has_expects || !is_own_call(call.class.as_ref()) {
                                rename_arguments(&usage, node, call.args.as_deref(), &mut renames);
                            }
                        }
                        Node::ExprNew(new) => rename_arguments(&usage, node, new.args.as_deref(), &mut renames),
                        Node::ExprArrayItem(item) => {
                            if is_test
                                && !has_expects
                                && let Some(create_mock) = item.val.as_ref().and_then(create_mock_call)
                            {
                                renames.insert(address(create_mock));
                            }
                        }
                        _ => {}
                    }
                    true
                });
                if is_test {
                    rename_assigned(&usage, method, &mut renames);
                }
            }
        });
        if renames.is_empty() {
            return;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            if let Node::ExprMethodCall(call) = node
                && renames.contains(&address(call))
            {
                rename_call(arena, node, "createStub");
            }
            true
        });
    }
}

fn address(call: &ExprMethodCall<'_>) -> *const ExprMethodCall<'static> {
    (call as *const ExprMethodCall<'_>).cast()
}

/// Whether a call is made on the test itself: `$this->`, `self::`,
/// `static::` or `parent::`.
fn is_own_call(target: Option<&Node<'_>>) -> bool {
    let Some(target) = target else {
        return false;
    };
    if let Some(name) = variable_name(target) {
        return name == "this";
    }
    let Node::Name(name) = target else {
        return false;
    };
    match name.parts.as_deref() {
        Some([Node::NamePart(part)]) => {
            matches!(text(part.value).to_lowercase().as_str(), "self" | "static" | "parent")
        }
        _ => false,
    }
}

fn rename_arguments(usage: &MockUsage<'_, '_>, call: &Node<'_>, arguments: Option<&[Node<'_>]>, renames: &mut Renames) {
    for (index, argument) in arguments.unwrap_or_default().iter().enumerate() {
        let Node::Argument(argument) = argument else {
            continue;
        };
        let Some(create_mock) = argument.expr.as_ref().and_then(create_mock_call) else {
            continue;
        };
        if usage.argument_needs_mock(call, index) != Some(false) {
            continue;
        }
        renames.insert(address(create_mock));
    }
}

fn rename_assigned(usage: &MockUsage<'_, '_>, method: &StmtClassMethod<'_>, renames: &mut Renames) {
    let Some(Node::StmtStmtList(body)) = &method.stmt else {
        return;
    };
    for statement in body.stmts.iter().flatten() {
        let Node::StmtExpression(expression) = statement else {
            continue;
        };
        let Some(Node::ExprAssign(assign)) = &expression.expr else {
            continue;
        };
        let Some(name) = assign.var.as_ref().and_then(variable_name) else {
            continue;
        };
        let Some(create_mock) = assign.expr.as_ref().and_then(create_mock_call) else {
            continue;
        };
        if usage.is_variable_used_for_mocking(method, name) || usage.is_variable_escaping_to_alias(method, name) {
            continue;
        }
        renames.insert(address(create_mock));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::assert_rule;

    #[test]
    fn keeps_a_mock_passed_to_the_test_s_own_method_while_the_class_configures_mocks() {
        assert_rule(
            &CreateStubOverCreateMockArg::new(),
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SkipArgumentStoredInProperty extends TestCase
{
    private $item;

    public function testThat()
    {
        $this->setItem($this->createMock(\stdClass::class));
        self::setItem($this->createMock(\stdClass::class));

        $this->item->expects($this->once())->method('someMethod');
    }

    private function setItem($item): void
    {
        $this->item = $item;
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SkipArgumentStoredInProperty extends TestCase
{
    private $item;

    public function testThat()
    {
        $this->setItem($this->createMock(\stdClass::class));
        self::setItem($this->createMock(\stdClass::class));

        $this->item->expects($this->once())->method('someMethod');
    }

    private function setItem($item): void
    {
        $this->item = $item;
    }
}"#,
        );
    }

    #[test]
    fn keeps_an_array_item_inside_an_anonymous_class() {
        assert_rule(
            &CreateStubOverCreateMockArg::new(),
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SkipArrayItemInAnonymousClass extends TestCase
{
    public function testThat()
    {
        $factory = new class {
            public function build(): array
            {
                return [$this->createMock('item')];
            }

            private function createMock(string $name): string
            {
                return $name;
            }
        };
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SkipArrayItemInAnonymousClass extends TestCase
{
    public function testThat()
    {
        $factory = new class {
            public function build(): array
            {
                return [$this->createMock('item')];
            }

            private function createMock(string $name): string
            {
                return $name;
            }
        };
    }
}"#,
        );
    }

    #[test]
    fn renames_a_mock_listed_in_an_array() {
        assert_rule(
            &CreateStubOverCreateMockArg::new(),
            r#"<?php
use PHPUnit\Framework\TestCase;

final class HandleArrayItem extends TestCase
{
    public function testThat()
    {
        $items = [
            $this->createMock(\stdClass::class),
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
            $this->createStub(\stdClass::class),
        ];
    }
}"#,
        );
    }

    #[test]
    fn renames_a_mock_assigned_to_a_variable_used_only_as_a_value() {
        assert_rule(
            &CreateStubOverCreateMockArg::new(),
            r#"<?php
use PHPUnit\Framework\TestCase;

final class HandleAssignedVariableMultipleTimes extends TestCase
{
    public function testThat()
    {
        $itemMock = $this->createMock(\stdClass::class);

        $items = [
            $itemMock
        ];

        $anotherValue = new \stdClass($itemMock);
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;

final class HandleAssignedVariableMultipleTimes extends TestCase
{
    public function testThat()
    {
        $itemMock = $this->createStub(\stdClass::class);

        $items = [
            $itemMock
        ];

        $anotherValue = new \stdClass($itemMock);
    }
}"#,
        );
    }

    #[test]
    fn renames_a_mock_passed_to_an_untyped_parameter_of_the_test_class() {
        assert_rule(
            &CreateStubOverCreateMockArg::new(),
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    public function test()
    {
        $this->someMethod($this->createMock(SomeClass::class));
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
        $this->someMethod($this->createStub(SomeClass::class));
    }

    private function someMethod($someClass)
    {
    }
}"#,
        );
    }

    #[test]
    fn skips_a_mock_passed_to_a_mockobject_parameter() {
        assert_rule(
            &CreateStubOverCreateMockArg::new(),
            r#"<?php
use PHPUnit\Framework\MockObject\MockObject;
use PHPUnit\Framework\TestCase;

final class SomeMockHelper
{
    public function __construct(MockObject $mock)
    {
    }
}

class SkipAsArgumentWithMockObjectType extends TestCase
{
    public function testFoo(): void
    {
        new SomeMockHelper($this->createMock(\DateTime::class));
    }
}"#,
            r#"<?php
use PHPUnit\Framework\MockObject\MockObject;
use PHPUnit\Framework\TestCase;

final class SomeMockHelper
{
    public function __construct(MockObject $mock)
    {
    }
}

class SkipAsArgumentWithMockObjectType extends TestCase
{
    public function testFoo(): void
    {
        new SomeMockHelper($this->createMock(\DateTime::class));
    }
}"#,
        );
    }

    #[test]
    fn skips_a_mock_passed_to_a_method_it_cannot_resolve() {
        assert_rule(
            &CreateStubOverCreateMockArg::new(),
            r#"<?php
use PHPUnit\Framework\TestCase;

class SomeFileWithMocks extends TestCase
{
    public function testThat()
    {
        $anyClass = new AnyClass();
        $anyClass->run($this->createMock(\stdClass::class));
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;

class SomeFileWithMocks extends TestCase
{
    public function testThat()
    {
        $anyClass = new AnyClass();
        $anyClass->run($this->createMock(\stdClass::class));
    }
}"#,
        );
    }

    #[test]
    fn skips_a_mock_assigned_to_a_property() {
        assert_rule(
            &CreateStubOverCreateMockArg::new(),
            r#"<?php
use PHPUnit\Framework\MockObject\MockObject;
use PHPUnit\Framework\TestCase;

final class SkipPropertyFetch extends TestCase
{
    private MockObject $item;

    public function testThat()
    {
        $this->item = $this->createMock(\stdClass::class);
    }
}"#,
            r#"<?php
use PHPUnit\Framework\MockObject\MockObject;
use PHPUnit\Framework\TestCase;

final class SkipPropertyFetch extends TestCase
{
    private MockObject $item;

    public function testThat()
    {
        $this->item = $this->createMock(\stdClass::class);
    }
}"#,
        );
    }

    #[test]
    fn skips_a_mock_variable_that_is_configured() {
        assert_rule(
            &CreateStubOverCreateMockArg::new(),
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    public function testThat()
    {
        $mock = $this->createMock(\stdClass::class);
        $mock->expects($this->once())->method('run');
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    public function testThat()
    {
        $mock = $this->createMock(\stdClass::class);
        $mock->expects($this->once())->method('run');
    }
}"#,
        );
    }

    #[test]
    fn skips_array_items_in_a_class_that_configures_mocks_with_expects() {
        assert_rule(
            &CreateStubOverCreateMockArg::new(),
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    public function testThat()
    {
        $items = [$this->createMock(\stdClass::class)];
        $this->configure($items);
    }

    private function configure(array $items)
    {
        $items[0]->expects($this->once())->method('run');
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    public function testThat()
    {
        $items = [$this->createMock(\stdClass::class)];
        $this->configure($items);
    }

    private function configure(array $items)
    {
        $items[0]->expects($this->once())->method('run');
    }
}"#,
        );
    }

    #[test]
    fn renames_with_signatures() {
        let callees = r#"<?php
namespace App;
final class Runner
{
    public function run(...$values) {}
    public static function staticRun(...$values) {}
    public static function mocked(\PHPUnit\Framework\MockObject\MockObject $mock) {}
}"#;
        let source = r#"<?php
use App\Runner;
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        Runner::staticRun($this->createMock(\stdClass::class));
        Runner::mocked($this->createMock(\stdClass::class));
        $runner = new Runner();
        $runner->run($this->createMock(\stdClass::class));
    }
}"#;
        let expected = r#"<?php
use App\Runner;
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        Runner::staticRun($this->createStub(\stdClass::class));
        Runner::mocked($this->createMock(\stdClass::class));
        $runner = new Runner();
        $runner->run($this->createStub(\stdClass::class));
    }
}"#;
        let mut signatures = Collector::new();
        for code in [callees, source] {
            crate::testing::with_root(code, |_, root| signatures.collect(root));
        }
        assert_rule(
            &CreateStubOverCreateMockArg::with_collector(Arc::new(signatures)),
            source,
            expected,
        );
    }
}
