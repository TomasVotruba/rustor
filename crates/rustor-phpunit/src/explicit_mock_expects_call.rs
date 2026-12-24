//! Prefixes `$mock->method()` in a test with `->expects($this->atLeastOnce())`,
//! as PHPUnit 12 wants a mock configured with an expectation; a stub is what a
//! test without one should create.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Node, StmtClassMethod};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::carboncall::method_call;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::phpunit::{
    TestClasses, call_name, inspect_local_scope, inspect_local_scope_mut, is_mock_object_type, is_test_case_call,
    is_test_method, method_statements, method_statements_mut, new_this_call, variable_name,
};

/// The test case factories that return a MockObject.
const CREATE_MOCK_METHODS: [&str; 4] = [
    "createmock",
    "createpartialmock",
    "createconfiguredmock",
    "createmockforintersectionofinterfaces",
];

/// Ports Rector's ExplicitMockExpectsCallRector.
#[derive(Default)]
pub struct ExplicitMockExpectsCall {
    class_registry: Option<Arc<Registry>>,
}

impl ExplicitMockExpectsCall {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for ExplicitMockExpectsCall {
    fn name(&self) -> &'static str {
        "explicit-mock-expects-call"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            if !test_classes.is_test_case(class) {
                return true;
            }
            for statement in class.stmts.iter_mut().flatten() {
                let Node::StmtClassMethod(method) = statement else {
                    continue;
                };
                if !is_test_method(method) {
                    continue;
                }
                let mocks = mock_variables(method);
                if mocks.is_empty() {
                    continue;
                }
                let Some(statements) = method_statements_mut(method) else {
                    continue;
                };
                inspect_local_scope_mut(statements, &mut |node| {
                    let is_mock_method_call = matches!(&*node, Node::ExprMethodCall(call)
                        if identifier_name(call.method.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("method"))
                            && call.var.as_ref().and_then(variable_name).is_some_and(|name| mocks.contains(name)));
                    if !is_mock_method_call {
                        return;
                    }
                    let Node::ExprMethodCall(call) = node else {
                        return;
                    };
                    let Some(receiver) = call.var.take() else {
                        return;
                    };
                    let expectation = new_this_call(arena, "atLeastOnce", Vec::new());
                    call.var = Some(method_call(arena, receiver, "expects", vec![expectation]));
                    changed = true;
                });
            }
            true
        });
        changed
    }
}

/// The variables provably holding a MockObject: a parameter typed as one or a
/// variable assigned a createMock() call, with no other write to it in the
/// method's own scope.
fn mock_variables(method: &StmtClassMethod<'_>) -> HashSet<String> {
    let mut mocks = HashSet::new();
    let mut other = HashSet::new();
    for param in method.params.iter().flatten() {
        let Node::Parameter(param) = param else {
            continue;
        };
        let Some(name) = param.var.as_ref().and_then(variable_name) else {
            continue;
        };
        if param.variadic_tkn.is_none() && param.r#type.as_ref().is_some_and(is_mock_object_type) {
            mocks.insert(name.to_string());
        } else {
            other.insert(name.to_string());
        }
    }
    let statements = method_statements(method);
    inspect_local_scope(statements, &mut |node| match node {
        Node::ExprAssign(assign) => {
            if let Some(name) = assign.var.as_ref().and_then(variable_name) {
                if assign.expr.as_ref().is_some_and(is_create_mock_call) {
                    mocks.insert(name.to_string());
                } else {
                    other.insert(name.to_string());
                }
                return;
            }
            mark_variables(assign.var.as_ref(), &mut other);
        }
        Node::ExprAssignReference(assign) => mark_variables(assign.var.as_ref(), &mut other),
        Node::StmtForeach(foreach) => {
            mark_variables(foreach.key.as_ref(), &mut other);
            mark_variables(foreach.var.as_ref(), &mut other);
        }
        Node::StmtGlobal(_) | Node::StmtStatic(_) | Node::StmtUnset(_) => mark_variables(Some(node), &mut other),
        _ => {}
    });
    // a closure can write back through a by-reference use
    for statement in statements {
        inspect(statement, &mut |node| {
            if let Node::ExprClosure(closure) = node {
                for use_node in closure.uses.iter().flatten() {
                    if let Node::ExprClosureUse(closure_use) = use_node
                        && closure_use.ampersand_tkn.is_some()
                    {
                        mark_variables(closure_use.var.as_ref(), &mut other);
                    }
                }
            }
            true
        });
    }
    mocks.retain(|name| !other.contains(name));
    mocks
}

fn mark_variables(node: Option<&Node<'_>>, names: &mut HashSet<String>) {
    let Some(node) = node else {
        return;
    };
    inspect(node, &mut |child| {
        if let Some(name) = variable_name(child) {
            names.insert(name.to_string());
        }
        true
    });
}

fn is_create_mock_call(expr: &Node<'_>) -> bool {
    is_test_case_call(expr, true)
        && call_name(expr).is_some_and(|name| CREATE_MOCK_METHODS.contains(&name.to_lowercase().as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn assert_unchanged(source: &str) {
        assert_rule(&ExplicitMockExpectsCall::default(), source, source);
    }

    #[test]
    fn adds_expects_to_a_created_mock() {
        assert_rule(
            &ExplicitMockExpectsCall::default(),
            r#"<?php
use PHPUnit\Framework\TestCase;

final class Fixture extends TestCase
{
    public function testMethod(): void
    {
        $someClass = $this->createMock(\stdClass::class);

        $someClass->method('some');
        $someClass
            ->method('other')
            ->willReturn(1);
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;

final class Fixture extends TestCase
{
    public function testMethod(): void
    {
        $someClass = $this->createMock(\stdClass::class);

        $someClass->expects($this->atLeastOnce())->method('some');
        $someClass->expects($this->atLeastOnce())
            ->method('other')
            ->willReturn(1);
    }
}"#,
        );
    }

    #[test]
    fn adds_expects_to_a_param_typed_mock_object() {
        assert_rule(
            &ExplicitMockExpectsCall::default(),
            r#"<?php
use PHPUnit\Framework\MockObject\MockObject;

final class ParamTest extends TestCase
{
    public function testMethod(MockObject $someClass): void
    {
        $someClass->method('some');
    }
}"#,
            r#"<?php
use PHPUnit\Framework\MockObject\MockObject;

final class ParamTest extends TestCase
{
    public function testMethod(MockObject $someClass): void
    {
        $someClass->expects($this->atLeastOnce())->method('some');
    }
}"#,
        );
    }

    #[test]
    fn skips_a_mock_already_expecting() {
        assert_unchanged(
            r#"<?php
final class SkipAlreadyFilled extends TestCase
{
    public function testMethod(): void
    {
        $someClass = $this->createMock(\stdClass::class);
        $someClass->expects($this->once())->method('some');
    }
}"#,
        );
    }

    #[test]
    fn skips_a_property_mock() {
        assert_unchanged(
            r#"<?php
final class SkipProperty extends TestCase
{
    private \PHPUnit\Framework\MockObject\MockObject $someClass;

    public function test(): void
    {
        $this->someClass->method('some');
    }
}"#,
        );
    }

    #[test]
    fn skips_set_up_and_helpers() {
        assert_unchanged(
            r#"<?php
final class SkipSetup extends TestCase
{
    protected function setUp(): void
    {
        $someClass = $this->createMock(\stdClass::class);
        $someClass->method('some');
    }

    private function decorateMock(): void
    {
        $someClass = $this->createMock(\stdClass::class);
        $someClass->method('some');
    }
}"#,
        );
    }

    #[test]
    fn skips_a_stub_and_a_variable_reassigned_to_something_else() {
        assert_unchanged(
            r#"<?php
final class SkipStub extends TestCase
{
    public function testMethod(): void
    {
        $stub = $this->createStub(\stdClass::class);
        $stub->method('some');

        $reassigned = $this->createMock(\stdClass::class);
        $reassigned = $this->other();
        $reassigned->method('some');
    }
}"#,
        );
    }
}
