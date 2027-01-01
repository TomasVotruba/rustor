//! Turns `$mock = $this->createMock(...)` in a test method into createStub()
//! when the mock is never configured (PHPUnit 12).

use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

use php_parser::ast::{Node, StmtClassMethod};

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classmember::methods;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::phpunit::{
    MockUsage, TestClasses, create_mock_call, is_test_method, rename_call, variable_name,
};

/// Renames unconfigured createMock() variables in test methods.
#[derive(Default)]
pub struct ExpressionCreateMockToCreateStub {
    signatures: Option<Arc<Collector>>,
    class_registry: Option<Arc<Registry>>,
}

impl ExpressionCreateMockToCreateStub {
    pub fn new() -> Self {
        Self::default()
    }

    /// Also resolves callees other files declare.
    pub fn with_collector(signatures: Arc<Collector>) -> Self {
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

impl Rule for ExpressionCreateMockToCreateStub {
    fn name(&self) -> &'static str {
        "expression-create-mock-to-create-stub"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["createmock"]
    }

    /// Renames a top-level `$mock = $this->createMock(...)` of a test method
    /// when the variable is never called on, never passed to a MockObject or
    /// unresolved method parameter, and never aliased while mocks are configured.
    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut renamed = HashSet::new();
        let tree: &Node<'a> = root;
        let test_classes = TestClasses::with_class_registry(tree, self.class_registry.as_deref());
        let types = match self.signatures.as_deref() {
            Some(signatures) => context.types(tree, Some(signatures)),
            None => context.file_types_alone(tree),
        };
        test_classes.each(tree, &mut |class| {
            let usage = MockUsage::new(class, tree)
                .with_signatures(self.signatures.as_deref())
                .with_types(Rc::clone(&types))
                .with_test_case(test_classes.is_test_case(class));
            for method in methods(class) {
                if !is_test_method(method) {
                    continue;
                }
                let Some(Node::StmtStmtList(body)) = &method.stmt else {
                    continue;
                };
                let statements = body.stmts.as_deref().unwrap_or_default();
                if statements.len() < 2 {
                    continue;
                }
                for statement in statements {
                    if let Some(call) = renamed_call(&usage, method, statement) {
                        renamed.insert(call);
                    }
                }
            }
        });
        if renamed.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            if let Node::ExprMethodCall(call) = node
                && renamed.contains(&(&**call as *const _ as usize))
            {
                rename_call(context.arena, node, "createStub");
            }
            true
        });
        true
    }
}

/// The address of the createMock() call the statement assigns to a variable
/// nothing configures.
fn renamed_call(usage: &MockUsage<'_, '_>, method: &StmtClassMethod<'_>, statement: &Node<'_>) -> Option<usize> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let Some(Node::ExprAssign(assign)) = &expression.expr else {
        return None;
    };
    let variable = variable_name(assign.var.as_ref()?)?;
    let create_mock = create_mock_call(assign.expr.as_ref()?)?;
    if create_mock.args.as_deref().unwrap_or_default().is_empty() {
        return None;
    }
    if usage.is_variable_used_for_mocking(method, variable) || usage.is_variable_escaping_to_alias(method, variable) {
        return None;
    }
    Some(create_mock as *const _ as usize)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn assert_unchanged(source: &str) {
        assert_rule(&ExpressionCreateMockToCreateStub::new(), source, source);
    }

    #[test]
    fn renames_a_mock_only_passed_on_as_a_value() {
        assert_rule(
            &ExpressionCreateMockToCreateStub::new(),
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    public function test()
    {
        $mock = $this->createMock(\stdClass::class);

        $someObject = new ClassWithDependency($mock);
        $this->assertSame($mock, $someObject->getDependency());
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    public function test()
    {
        $mock = $this->createStub(\stdClass::class);

        $someObject = new ClassWithDependency($mock);
        $this->assertSame($mock, $someObject->getDependency());
    }
}"#,
        );
    }

    #[test]
    fn renames_a_mock_put_in_an_array_argument() {
        assert_rule(
            &ExpressionCreateMockToCreateStub::new(),
            r#"<?php
use PHPUnit\Framework\TestCase;

final class PutInArrayArgument extends TestCase
{
    public function test()
    {
        $mock = $this->createMock(\stdClass::class);

        $someObject = new ClassWithDependency([$mock]);
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;

final class PutInArrayArgument extends TestCase
{
    public function test()
    {
        $mock = $this->createStub(\stdClass::class);

        $someObject = new ClassWithDependency([$mock]);
    }
}"#,
        );
    }

    #[test]
    fn skips_a_mock_that_is_configured() {
        assert_unchanged(
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SkipMocking extends TestCase
{
    public function test()
    {
        $mock = $this->createMock(\stdClass::class);
        $mock->expects($this->once())->method('someMethod')->willReturn('someValue');
    }
}"#,
        );
    }

    #[test]
    fn skips_a_mock_configured_in_a_helper_method() {
        assert_unchanged(
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SkipExpectsInHelperMethod extends TestCase
{
    public function test()
    {
        $client = $this->createMock(Client::class);
        $connection = new Connection($client);
        $this->expectPipeline($client, ['key']);
    }

    private function expectPipeline(Client $client, array $keys): void
    {
        $client->expects($this->once())->method('pipeline');
    }
}"#,
        );
    }

    #[test]
    fn skips_a_mock_passed_as_variadic_or_pushed_to_a_property_in_a_helper_method() {
        assert_unchanged(
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SkipKeptInHelperMethod extends TestCase
{
    private array $items = [];

    public function testVariadic()
    {
        $item = $this->createMock(Item::class);
        $this->expectAll($item);
    }

    public function testPushed()
    {
        $item = $this->createMock(Item::class);
        $this->addItem($item);
    }

    private function expectAll(Item ...$items): void
    {
        foreach ($items as $item) {
            $item->expects($this->once())->method('run');
        }
    }

    private function addItem(Item $item): void
    {
        array_push($this->items, $item);
    }
}"#,
        );
    }

    #[test]
    fn skips_a_mock_configured_through_a_foreach_alias() {
        assert_unchanged(
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SkipForeachAlias extends TestCase
{
    public function test()
    {
        $a = $this->createMock(\stdClass::class);
        $b = $this->createMock(\stdClass::class);
        foreach ([$a, $b] as $mock) {
            $mock->expects($this->once())->method('someMethod');
        }
    }
}"#,
        );
    }

    #[test]
    fn skips_a_mock_captured_by_a_closure() {
        assert_unchanged(
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SkipClosureByValue extends TestCase
{
    public function test()
    {
        $a = $this->createMock(\stdClass::class);
        $configure = function () use ($a) {
            $a->expects($this->once())->method('someMethod');
        };
        $configure();
    }
}"#,
        );
    }

    #[test]
    fn skips_a_mock_passed_to_a_mock_object_parameter_by_name() {
        assert_unchanged(
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SkipUsedAsNextArgMockObjectTypeNamed extends TestCase
{
    public function test()
    {
        $mock = $this->createMock(ClassWithDependency::class);
        $this->configureMock(mock: $mock, otherParam: 1);
    }

    private function configureMock($otherParam, \PHPUnit\Framework\MockObject\MockObject $mock)
    {
        $mock->method('someMethod')->willReturn(1);
    }
}"#,
        );
    }

    #[test]
    fn skips_a_mock_passed_to_a_method_it_cannot_resolve() {
        assert_unchanged(
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    public function test()
    {
        $mock = $this->createMock(\stdClass::class);
        $this->service->configure($mock);
    }
}"#,
        );
    }

    #[test]
    fn skips_a_mock_assigned_to_a_property() {
        assert_unchanged(
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SkipPropertyForExternalScope extends TestCase
{
    public function test()
    {
        $this->mock = $this->createMock(\stdClass::class);
        $this->assertSame($this->mock, $other);
    }
}"#,
        );
    }

    #[test]
    fn renames_a_mock_passed_to_a_method_other_files_declare() {
        let callees = r#"<?php
namespace App;
final class Runner
{
    public function run(\stdClass $value) {}
    public function mocked(\PHPUnit\Framework\MockObject\MockObject $mock) {}
}"#;
        let source = r#"<?php
use App\Runner;
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $runner = new Runner();
        $value = $this->createMock(\stdClass::class);
        $runner->run($value);
        $mock = $this->createMock(\stdClass::class);
        $runner->mocked($mock);
    }
}"#;
        let expected = r#"<?php
use App\Runner;
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $runner = new Runner();
        $value = $this->createStub(\stdClass::class);
        $runner->run($value);
        $mock = $this->createMock(\stdClass::class);
        $runner->mocked($mock);
    }
}"#;
        let mut signatures = Collector::new();
        for code in [callees, source] {
            rustor_base::testing::with_root(code, |_, root| signatures.collect(root));
        }
        assert_rule(
            &ExpressionCreateMockToCreateStub::with_collector(Arc::new(signatures)),
            source,
            expected,
        );
    }
}
