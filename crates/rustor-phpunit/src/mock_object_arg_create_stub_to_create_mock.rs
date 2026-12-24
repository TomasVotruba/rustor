//! Turns `$x = $this->createStub()` into createMock() when $x is passed to a
//! method of the same test case whose parameter requires a MockObject, which a
//! stub is not.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Argument, ExprMethodCall, Node, Parameter, StmtClass, StmtClassMethod};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::localcallee::is_this;
use rustor_base::rule::internal::nodeutil::{identifier_name, name_text, text};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::phpunit::{
    TestClasses, call_name, inspect_local_scope, is_mock_object_type, is_test_case_call, method_statements,
    rename_call, variable_name,
};

/// Ports Rector's MockObjectArgCreateStubToCreateMockRector.
#[derive(Default)]
pub struct MockObjectArgCreateStubToCreateMock {
    class_registry: Option<Arc<Registry>>,
}

impl MockObjectArgCreateStubToCreateMock {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

type Methods<'t, 'a> = HashMap<String, &'t StmtClassMethod<'a>>;

impl Rule for MockObjectArgCreateStubToCreateMock {
    fn name(&self) -> &'static str {
        "mock-object-arg-create-stub-to-create-mock"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let mut renamed = HashSet::new();
        test_classes.each(root, &mut |class| {
            let methods = class_methods(class);
            for method in methods.values() {
                refactor_method(method, &methods, &mut renamed);
            }
        });
        if renamed.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            if matches!(node, Node::ExprMethodCall(call) if renamed.contains(&address(call))) {
                rename_call(context.arena, node, "createMock");
            }
            true
        });
        true
    }
}

fn class_methods<'t, 'a>(class: &'t StmtClass<'a>) -> Methods<'t, 'a> {
    let mut methods = HashMap::new();
    for statement in class.stmts.iter().flatten() {
        if let Node::StmtClassMethod(method) = statement
            && let Some(name) = identifier_name(method.name.as_ref())
        {
            methods.insert(name.to_lowercase(), &**method);
        }
    }
    methods
}

fn refactor_method<'a>(method: &StmtClassMethod<'a>, methods: &Methods<'_, 'a>, renamed: &mut HashSet<usize>) {
    let statements = method_statements(method);
    for (variable, create_stub) in collect_create_stub_assigns(statements) {
        if is_passed_as_mock_object_arg(statements, variable, methods) {
            renamed.insert(address(create_stub));
        }
    }
}

/// Maps each variable a top-level statement assigns `$this->createStub(...)`
/// to that call; a later assignment wins.
fn collect_create_stub_assigns<'t, 'a>(statements: &'t [Node<'a>]) -> HashMap<&'a str, &'t ExprMethodCall<'a>> {
    let mut calls = HashMap::new();
    for statement in statements {
        let Node::StmtExpression(expression) = statement else {
            continue;
        };
        let Some(Node::ExprAssign(assign)) = &expression.expr else {
            continue;
        };
        let Some(variable) = assign.var.as_ref().and_then(variable_name) else {
            continue;
        };
        let Some(call_node @ Node::ExprMethodCall(call)) = &assign.expr else {
            continue;
        };
        if !is_test_case_call(call_node, true) {
            continue;
        }
        if call_name(call_node).is_some_and(|name| name.eq_ignore_ascii_case("createStub")) {
            calls.insert(variable, &**call);
        }
    }
    calls
}

fn is_passed_as_mock_object_arg<'a>(statements: &[Node<'a>], variable: &str, methods: &Methods<'_, 'a>) -> bool {
    let mut found = false;
    inspect_local_scope(statements, &mut |node| {
        if found {
            return;
        }
        let Some((callee, arguments)) = local_callee(node, methods) else {
            return;
        };
        for (index, argument) in arguments.iter().enumerate() {
            let Node::Argument(argument) = argument else {
                continue;
            };
            if argument.variadic_tkn.is_some() || argument.expr.as_ref().and_then(variable_name) != Some(variable) {
                continue;
            }
            if match_param(callee, argument, index)
                .and_then(|param| param.r#type.as_ref())
                .is_some_and(is_mock_object_type)
            {
                found = true;
                return;
            }
        }
    });
    found
}

/// Resolves `$this->name()`, `self::name()` and `static::name()` to the method
/// the test case declares under that name.
fn local_callee<'t, 'm, 'a>(
    node: &'t Node<'a>,
    methods: &Methods<'m, 'a>,
) -> Option<(&'m StmtClassMethod<'a>, &'t [Node<'a>])> {
    let arguments = match node {
        Node::ExprMethodCall(call) if is_this(call.var.as_ref()) => call.args.as_deref(),
        Node::ExprStaticCall(call) => {
            let class = call.class.as_ref().map(name_text).unwrap_or_default().to_lowercase();
            if class != "self" && class != "static" {
                return None;
            }
            call.args.as_deref()
        }
        _ => return None,
    };
    let method = methods.get(&call_name(node)?.to_lowercase())?;
    Some((method, arguments.unwrap_or_default()))
}

fn match_param<'t, 'a>(
    method: &'t StmtClassMethod<'a>,
    argument: &Argument<'_>,
    index: usize,
) -> Option<&'t Parameter<'a>> {
    let params = method.params.as_deref().unwrap_or_default();
    if let Some(name) = &argument.name {
        let Node::Identifier(identifier) = name else {
            return None;
        };
        let name = text(identifier.value);
        return params.iter().find_map(|param| match param {
            Node::Parameter(param) if param.var.as_ref().and_then(variable_name) == Some(name) => Some(&**param),
            _ => None,
        });
    }
    match params.get(index)? {
        Node::Parameter(param) => Some(param),
        _ => None,
    }
}

fn address(call: &ExprMethodCall<'_>) -> usize {
    std::ptr::from_ref(call) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn switches_to_createmock_when_passed_to_a_mockobject_param() {
        assert_rule(
            &MockObjectArgCreateStubToCreateMock::default(),
            r#"<?php
use PHPUnit\Framework\MockObject\MockObject;
use PHPUnit\Framework\TestCase;

final class PassedToMockObjectParam extends TestCase
{
    public function test()
    {
        $user = $this->createStub(SomeUser::class);
        $this->prepareUserMock($user);
    }

    private function prepareUserMock(MockObject $user): void
    {
        $user->expects($this->once())->method('getId');
    }
}"#,
            r#"<?php
use PHPUnit\Framework\MockObject\MockObject;
use PHPUnit\Framework\TestCase;

final class PassedToMockObjectParam extends TestCase
{
    public function test()
    {
        $user = $this->createMock(SomeUser::class);
        $this->prepareUserMock($user);
    }

    private function prepareUserMock(MockObject $user): void
    {
        $user->expects($this->once())->method('getId');
    }
}"#,
        );
    }

    #[test]
    fn matches_a_named_argument_and_a_later_position() {
        assert_rule(
            &MockObjectArgCreateStubToCreateMock::default(),
            r#"<?php
use PHPUnit\Framework\MockObject\MockObject;
final class NamedArg extends TestCase
{
    public function test()
    {
        $user = $this->createStub(SomeUser::class);
        $other = $this->createStub(SomeUser::class);
        $this->prepareUserMock(user: $user);
        self::prepareCommon('event', $other);
    }

    private function prepareUserMock(MockObject $user): void {}

    private static function prepareCommon(string $event, MockObject&SomeUser $user): void {}
}"#,
            r#"<?php
use PHPUnit\Framework\MockObject\MockObject;
final class NamedArg extends TestCase
{
    public function test()
    {
        $user = $this->createMock(SomeUser::class);
        $other = $this->createMock(SomeUser::class);
        $this->prepareUserMock(user: $user);
        self::prepareCommon('event', $other);
    }

    private function prepareUserMock(MockObject $user): void {}

    private static function prepareCommon(string $event, MockObject&SomeUser $user): void {}
}"#,
        );
    }

    #[test]
    fn skips_a_plain_param_type() {
        assert_rule(
            &MockObjectArgCreateStubToCreateMock::default(),
            r#"<?php
final class SkipPlainParamType extends TestCase
{
    public function test()
    {
        $user = $this->createStub(SomeUser::class);
        $this->useUser($user);
    }

    private function useUser(SomeUser $user): void {}
}"#,
            r#"<?php
final class SkipPlainParamType extends TestCase
{
    public function test()
    {
        $user = $this->createStub(SomeUser::class);
        $this->useUser($user);
    }

    private function useUser(SomeUser $user): void {}
}"#,
        );
    }

    #[test]
    fn skips_a_nullable_mockobject_param() {
        assert_rule(
            &MockObjectArgCreateStubToCreateMock::default(),
            r#"<?php
use PHPUnit\Framework\MockObject\MockObject;
final class SkipNullable extends TestCase
{
    public function test()
    {
        $user = $this->createStub(SomeUser::class);
        $this->useUser($user);
    }

    private function useUser(?MockObject $user): void {}
}"#,
            r#"<?php
use PHPUnit\Framework\MockObject\MockObject;
final class SkipNullable extends TestCase
{
    public function test()
    {
        $user = $this->createStub(SomeUser::class);
        $this->useUser($user);
    }

    private function useUser(?MockObject $user): void {}
}"#,
        );
    }

    #[test]
    fn skips_a_stub_only_configured() {
        assert_rule(
            &MockObjectArgCreateStubToCreateMock::default(),
            r#"<?php
final class SkipStubOnlyUsage extends TestCase
{
    public function test()
    {
        $user = $this->createStub(SomeUser::class);
        $user->method('getId')->willReturn(1);
        $this->assertSame(1, $user->getId());
    }
}"#,
            r#"<?php
final class SkipStubOnlyUsage extends TestCase
{
    public function test()
    {
        $user = $this->createStub(SomeUser::class);
        $user->method('getId')->willReturn(1);
        $this->assertSame(1, $user->getId());
    }
}"#,
        );
    }

    #[test]
    fn skips_a_method_the_class_does_not_declare() {
        assert_rule(
            &MockObjectArgCreateStubToCreateMock::default(),
            r#"<?php
final class SkipForeignMethod extends TestCase
{
    public function test()
    {
        $user = $this->createStub(SomeUser::class);
        $this->inheritedHelper($user);
    }
}"#,
            r#"<?php
final class SkipForeignMethod extends TestCase
{
    public function test()
    {
        $user = $this->createStub(SomeUser::class);
        $this->inheritedHelper($user);
    }
}"#,
        );
    }
}
