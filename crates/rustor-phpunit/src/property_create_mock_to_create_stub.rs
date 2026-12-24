//! Turns a MockObject property created in setUp() with createMock() into a
//! Stub created with createStub(), when no test configures it (PHPUnit 12).

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Arena, Node, StmtClass, StmtClassMethod};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classmember::methods;
use rustor_base::rule::internal::classscope::has_final_modifier;
use rustor_base::rule::internal::localcallee::is_this;
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, has_modifier_in, identifier_name, name_text, text};
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token};
use rustor_base::rule::internal::phpunit::{
    MOCK_OBJECT_CLASS, MockUsage, STUB_CLASS, TestClasses, call_name, create_mock_call, find_property, rename_call,
};

/// Renames setUp() createMock() property mocks nothing configures.
#[derive(Default)]
pub struct PropertyCreateMockToCreateStub {
    class_registry: Option<Arc<Registry>>,
}

impl PropertyCreateMockToCreateStub {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for PropertyCreateMockToCreateStub {
    fn name(&self) -> &'static str {
        "property-create-mock-to-create-stub"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["createmock"]
    }

    /// Renames `$this->property = $this->createMock(...)` in setUp() and turns
    /// the property's MockObject type into Stub, when the property is typed
    /// MockObject (alone, nullable or in an intersection), is the only one in
    /// its declaration, and no method calls on it or passes it to a MockObject
    /// or unresolved parameter. Abstract and base test classes are skipped.
    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let mut calls = HashSet::new();
        let mut properties = HashSet::new();
        let tree: &Node<'a> = root;
        test_classes.each(tree, &mut |class| {
            if should_skip_class(class) {
                return;
            }
            let Some(set_up) = methods(class).into_iter().find(|method| {
                identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("setUp"))
            }) else {
                return;
            };
            let usage = MockUsage::new(class, tree).with_test_case(test_classes.is_test_case(class));
            let extendable = !has_final_modifier(class);
            for (property_name, call) in create_mock_assigns(set_up) {
                let Some(list) = find_property(class, property_name) else {
                    continue;
                };
                let key = list as *const _ as usize;
                if list.props.as_deref().unwrap_or_default().len() != 1 || properties.contains(&key) {
                    continue;
                }
                if extendable && !has_modifier_in(list.modifiers.as_deref(), "private") {
                    continue;
                }
                if !list.r#type.as_ref().is_some_and(has_mock_object_type) {
                    continue;
                }
                if usage.is_property_used_for_mocking(property_name) {
                    continue;
                }
                calls.insert(call);
                properties.insert(key);
            }
        });
        if calls.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            match node {
                Node::ExprMethodCall(call) if calls.contains(&(&**call as *const _ as usize)) => {
                    rename_call(arena, node, "createStub");
                }
                Node::ExprStaticCall(call) if calls.contains(&(&**call as *const _ as usize)) => {
                    rename_call(arena, node, "createStub");
                }
                Node::StmtPropertyList(list) if properties.contains(&(&**list as *const _ as usize)) => {
                    if let Some(type_node) = &mut list.r#type {
                        stub_type(arena, type_node);
                    }
                }
                _ => {}
            }
            true
        });
        true
    }
}

fn should_skip_class(class: &StmtClass<'_>) -> bool {
    if has_modifier_in(class.modifiers.as_deref(), "abstract") {
        return true;
    }
    let Some(Node::Identifier(identifier)) = &class.name else {
        return true;
    };
    let name = text(identifier.value);
    name.ends_with("TestCase") || name.starts_with("Abstract")
}

/// The property names and call addresses of the top-level
/// `$this->name = $this->createMock(...)` statements of setUp().
fn create_mock_assigns<'t>(set_up: &StmtClassMethod<'t>) -> Vec<(&'t str, usize)> {
    let Some(Node::StmtStmtList(body)) = &set_up.stmt else {
        return Vec::new();
    };
    let mut assigns = Vec::new();
    for statement in body.stmts.iter().flatten() {
        let Node::StmtExpression(expression) = statement else {
            continue;
        };
        let Some(Node::ExprAssign(assign)) = &expression.expr else {
            continue;
        };
        let Some(Node::ExprPropertyFetch(fetch)) = &assign.var else {
            continue;
        };
        if !is_this(fetch.var.as_ref()) {
            continue;
        }
        let Some(Node::Identifier(property_name)) = &fetch.prop else {
            continue;
        };
        let Some(call) = assign.expr.as_ref().and_then(create_mock_call_key) else {
            continue;
        };
        assigns.push((text(property_name.value), call));
    }
    assigns
}

/// The address of a `$this->createMock()`, `self::createMock()` or
/// `static::createMock()` call.
fn create_mock_call_key(expr: &Node<'_>) -> Option<usize> {
    if let Some(call) = create_mock_call(expr) {
        return Some(call as *const _ as usize);
    }
    let Node::ExprStaticCall(call) = expr else {
        return None;
    };
    if !call_name(expr).is_some_and(|name| name.eq_ignore_ascii_case("createMock")) {
        return None;
    }
    let class_name = call.class.as_ref().map(name_text).unwrap_or_default().to_lowercase();
    matches!(class_name.as_str(), "self" | "static").then_some(&**call as *const _ as usize)
}

fn has_mock_object_type(type_node: &Node<'_>) -> bool {
    match type_node {
        Node::Nullable(nullable) => nullable.expr.as_ref().is_some_and(is_mock_object_name),
        Node::Intersection(intersection) => intersection.types.iter().flatten().any(is_mock_object_name),
        _ => is_mock_object_name(type_node),
    }
}

fn is_mock_object_name(type_node: &Node<'_>) -> bool {
    if !matches!(type_node, Node::Name(_) | Node::NameFullyQualified(_)) {
        return false;
    }
    let resolved = resolved_name(type_node).unwrap_or_default();
    resolved
        .strip_prefix('\\')
        .unwrap_or(resolved)
        .eq_ignore_ascii_case(MOCK_OBJECT_CLASS)
}

/// Swaps the MockObject name of the type for Stub, in place for a nullable or
/// intersection type.
fn stub_type<'a>(arena: &'a Arena, type_node: &mut Node<'a>) {
    match type_node {
        Node::Nullable(nullable) => {
            if let Some(expr) = &mut nullable.expr {
                *expr = stub_name(arena, expr);
            }
        }
        Node::Intersection(intersection) => {
            for member in intersection.types.iter_mut().flatten() {
                if is_mock_object_name(member) {
                    *member = stub_name(arena, member);
                }
            }
        }
        _ => *type_node = stub_name(arena, type_node),
    }
}

fn stub_name<'a>(arena: &'a Arena, replaced: &Node<'a>) -> Node<'a> {
    let trivia = leading_token(replaced).and_then(|token| token.free_floating);
    fully_qualified_name(arena, STUB_CLASS, trivia)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn assert_unchanged(source: &str) {
        assert_rule(&PropertyCreateMockToCreateStub::default(), source, source);
    }

    #[test]
    fn turns_an_unconfigured_property_mock_into_a_stub() {
        assert_rule(
            &PropertyCreateMockToCreateStub::default(),
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    private \PHPUnit\Framework\MockObject\MockObject $someMock;

    protected function setUp(): void
    {
        $this->someMock = $this->createMock(\stdClass::class);
    }

    public function testThis()
    {
        $this->assertSame('...', $this->someMock);
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    private \PHPUnit\Framework\MockObject\Stub $someMock;

    protected function setUp(): void
    {
        $this->someMock = $this->createStub(\stdClass::class);
    }

    public function testThis()
    {
        $this->assertSame('...', $this->someMock);
    }
}"#,
        );
    }

    #[test]
    fn swaps_mock_object_inside_an_intersection_type() {
        assert_rule(
            &PropertyCreateMockToCreateStub::default(),
            r#"<?php
use PHPUnit\Framework\MockObject\MockObject;
use PHPUnit\Framework\TestCase;

final class IntersectionTypeTest extends TestCase
{
    private MockObject&\stdClass $someMock;

    protected function setUp(): void
    {
        $this->someMock = $this->createMock(\stdClass::class);
    }
}"#,
            r#"<?php
use PHPUnit\Framework\MockObject\MockObject;
use PHPUnit\Framework\TestCase;

final class IntersectionTypeTest extends TestCase
{
    private \PHPUnit\Framework\MockObject\Stub&\stdClass $someMock;

    protected function setUp(): void
    {
        $this->someMock = $this->createStub(\stdClass::class);
    }
}"#,
        );
    }

    #[test]
    fn skips_a_property_configured_with_expects() {
        assert_unchanged(
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SkipPropertyUse extends TestCase
{
    private \PHPUnit\Framework\MockObject\MockObject $someMock;

    protected function setUp(): void
    {
        $this->someMock = $this->createMock(\stdClass::class);
    }

    public function testThis()
    {
        $this->someMock->expects($this->atLeastOnce())->method('something');
    }
}"#,
        );
    }

    #[test]
    fn skips_a_property_configured_inside_a_closure() {
        assert_unchanged(
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SkipPropertyUsedInClosure extends TestCase
{
    private \PHPUnit\Framework\MockObject\MockObject $someMock;

    protected function setUp(): void
    {
        $this->someMock = $this->createMock(\stdClass::class);
    }

    public function testThis()
    {
        $builder->method('add')->willReturnCallback(function () {
            $this->someMock->expects($this->once())->method('something');
        });
    }
}"#,
        );
    }

    #[test]
    fn skips_an_abstract_class() {
        assert_unchanged(
            r#"<?php
use PHPUnit\Framework\TestCase;

abstract class SkipAbstractClass extends TestCase
{
    private \PHPUnit\Framework\MockObject\MockObject $someMock;

    protected function setUp(): void
    {
        $this->someMock = $this->createMock(\stdClass::class);
    }
}"#,
        );
    }

    #[test]
    fn skips_a_protected_property_of_an_extendable_class() {
        assert_unchanged(
            r#"<?php
use PHPUnit\Framework\TestCase;

class SomeTest extends TestCase
{
    protected \PHPUnit\Framework\MockObject\MockObject $someMock;

    protected function setUp(): void
    {
        $this->someMock = $this->createMock(\stdClass::class);
    }
}"#,
        );
    }

    #[test]
    fn skips_an_undeclared_property() {
        assert_unchanged(
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SkipPropertyNotExistsTest extends TestCase
{
    protected function setUp(): void
    {
        $this->someMock = $this->createMock(\stdClass::class);
    }
}"#,
        );
    }
}
