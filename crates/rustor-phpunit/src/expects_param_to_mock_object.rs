//! Types a private test helper's parameter as MockObject when the helper calls
//! expects() on it, which only a mock offers.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Arena, Node, Parameter, StmtClassMethod};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::{self, doc_comment, method_leading_token};
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, has_modifier};
use rustor_base::rule::internal::nodewalk::{leading_token, set_leading_trivia};
use rustor_base::rule::internal::phpunit::{
    MOCK_OBJECT_CLASS, TestClasses, call_name, inspect_local_scope, mentions_mock_object, method_statements,
    variable_name,
};
use rustor_base::rule::internal::tokens;

/// Ports Rector's ExpectsParamToMockObjectRector.
#[derive(Default)]
pub struct ExpectsParamToMockObject {
    class_registry: Option<Arc<Registry>>,
}

impl ExpectsParamToMockObject {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for ExpectsParamToMockObject {
    fn name(&self) -> &'static str {
        "expects-param-to-mock-object"
    }

    /// Retypes the parameters of private methods in test cases.
    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        test_classes.each_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return;
            };
            for statement in class.stmts.iter_mut().flatten() {
                if let Node::StmtClassMethod(method) = statement {
                    changed |= refactor_method(context.arena, method);
                }
            }
        });
        changed
    }
}

fn refactor_method<'a>(arena: &'a Arena, method: &mut StmtClassMethod<'a>) -> bool {
    let retyped = retyped_params(method);
    for (index, param) in method.params.iter_mut().flatten().enumerate() {
        if let Node::Parameter(param) = param
            && retyped.contains(&index)
        {
            set_mock_object_type(arena, param);
        }
    }
    !retyped.is_empty()
}

/// The indexes of the parameters to type MockObject.
fn retyped_params(method: &StmtClassMethod<'_>) -> HashSet<usize> {
    let mut retyped = HashSet::new();
    if !has_modifier(method, "private") || method.stmt.is_none() {
        return retyped;
    }
    let statements = method_statements(method);
    let documented = documented_params(method);
    for (index, param) in method.params.iter().flatten().enumerate() {
        let Node::Parameter(param) = param else {
            continue;
        };
        if param.variadic_tkn.is_some() {
            continue;
        }
        let Some(name) = param.var.as_ref().and_then(variable_name) else {
            continue;
        };
        if param.r#type.as_ref().is_some_and(mentions_mock_object) {
            continue;
        }
        // a @param tag would contradict the new type
        if documented.contains(&format!("${name}")) {
            continue;
        }
        if is_expects_called_on(statements, name) {
            retyped.insert(index);
        }
    }
    retyped
}

fn documented_params(method: &StmtClassMethod<'_>) -> HashSet<String> {
    let Some((_, comment)) = doc_comment(method_leading_token(method)) else {
        return HashSet::new();
    };
    docblock::parse(comment)
        .params
        .into_iter()
        .map(|param| param.name)
        .collect()
}

fn is_expects_called_on(statements: &[Node<'_>], variable: &str) -> bool {
    let mut found = false;
    inspect_local_scope(statements, &mut |node| {
        if let Node::ExprMethodCall(call) = node
            && call.var.as_ref().and_then(variable_name) == Some(variable)
            && call_name(node) == Some("expects")
        {
            found = true;
        }
    });
    found
}

fn set_mock_object_type<'a>(arena: &'a Arena, param: &mut Parameter<'a>) {
    if let Some(old_type) = &param.r#type {
        let trivia = leading_token(old_type).and_then(|leading| leading.free_floating);
        param.r#type = Some(fully_qualified_name(arena, MOCK_OBJECT_CLASS, trivia));
        return;
    }
    let space = tokens::whitespace(arena, " ");
    let trivia = if let Some(ampersand) = param.ampersand_tkn {
        param.ampersand_tkn = Some(tokens::with_trivia(arena, ampersand, space));
        ampersand.free_floating
    } else {
        let Some(var) = &mut param.var else {
            return;
        };
        let trivia = leading_token(var).and_then(|leading| leading.free_floating);
        set_leading_trivia(arena, var, space);
        trivia
    };
    param.r#type = Some(fully_qualified_name(arena, MOCK_OBJECT_CLASS, trivia));
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn types_a_param_expects_is_called_on() {
        assert_rule(
            &ExpectsParamToMockObject::default(),
            r#"<?php
use PHPUnit\Framework\TestCase;

final class ExpectsOnParam extends TestCase
{
    private function prepareUserMock(SomeUser $user): void
    {
        $user->expects($this->once())
            ->method('getId')
            ->willReturn(1);
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;

final class ExpectsOnParam extends TestCase
{
    private function prepareUserMock(\PHPUnit\Framework\MockObject\MockObject $user): void
    {
        $user->expects($this->once())
            ->method('getId')
            ->willReturn(1);
    }
}"#,
        );
    }

    #[test]
    fn types_only_the_param_expects_is_called_on() {
        assert_rule(
            &ExpectsParamToMockObject::default(),
            r#"<?php
final class OnlyExpectsParam extends \PHPUnit\Framework\TestCase
{
    private function prepareUserMock(SomeUser $user, SomeUser $anotherUser): void
    {
        $anotherUser->getId();

        $user->expects($this->once())
            ->method('getId');
    }
}"#,
            r#"<?php
final class OnlyExpectsParam extends \PHPUnit\Framework\TestCase
{
    private function prepareUserMock(\PHPUnit\Framework\MockObject\MockObject $user, SomeUser $anotherUser): void
    {
        $anotherUser->getId();

        $user->expects($this->once())
            ->method('getId');
    }
}"#,
        );
    }

    #[test]
    fn types_an_untyped_param() {
        assert_rule(
            &ExpectsParamToMockObject::default(),
            r#"<?php
final class UntypedParam extends TestCase
{
    private function prepare($user)
    {
        $user->expects($this->once())->method('getId');
    }
}"#,
            r#"<?php
final class UntypedParam extends TestCase
{
    private function prepare(\PHPUnit\Framework\MockObject\MockObject $user)
    {
        $user->expects($this->once())->method('getId');
    }
}"#,
        );
    }

    #[test]
    fn skips_a_param_documented_by_param() {
        assert_rule(
            &ExpectsParamToMockObject::default(),
            r#"<?php
final class SkipDocblockParam extends TestCase
{
    /**
     * @param SomeUser $user
     */
    private function prepareUserMock(SomeUser $user): void
    {
        $user->expects($this->once())->method('getId');
    }
}"#,
            r#"<?php
final class SkipDocblockParam extends TestCase
{
    /**
     * @param SomeUser $user
     */
    private function prepareUserMock(SomeUser $user): void
    {
        $user->expects($this->once())->method('getId');
    }
}"#,
        );
    }

    #[test]
    fn skips_an_intersection_with_mockobject() {
        assert_rule(
            &ExpectsParamToMockObject::default(),
            r#"<?php
use PHPUnit\Framework\MockObject\MockObject;
final class SkipIntersectionParam extends TestCase
{
    private function prepareUserMock(SomeUser&MockObject $user): void
    {
        $user->expects($this->once())->method('getId');
    }
}"#,
            r#"<?php
use PHPUnit\Framework\MockObject\MockObject;
final class SkipIntersectionParam extends TestCase
{
    private function prepareUserMock(SomeUser&MockObject $user): void
    {
        $user->expects($this->once())->method('getId');
    }
}"#,
        );
    }

    #[test]
    fn skips_a_public_method() {
        assert_rule(
            &ExpectsParamToMockObject::default(),
            r#"<?php
final class SkipPublicMethod extends TestCase
{
    public function prepareUserMock(SomeUser $user): void
    {
        $user->expects($this->once())->method('getId');
    }
}"#,
            r#"<?php
final class SkipPublicMethod extends TestCase
{
    public function prepareUserMock(SomeUser $user): void
    {
        $user->expects($this->once())->method('getId');
    }
}"#,
        );
    }

    #[test]
    fn skips_a_class_that_is_no_test_case() {
        assert_rule(
            &ExpectsParamToMockObject::default(),
            r#"<?php
final class SkipNonTestClass
{
    private function prepareUserMock(SomeUser $user): void
    {
        $user->expects($this->once())->method('getId');
    }
}"#,
            r#"<?php
final class SkipNonTestClass
{
    private function prepareUserMock(SomeUser $user): void
    {
        $user->expects($this->once())->method('getId');
    }
}"#,
        );
    }

    #[test]
    fn skips_expects_inside_a_closure() {
        assert_rule(
            &ExpectsParamToMockObject::default(),
            r#"<?php
final class SkipClosure extends TestCase
{
    private function prepareUserMock(SomeUser $user): void
    {
        $callback = function ($user) {
            $user->expects($this->once());
        };
    }
}"#,
            r#"<?php
final class SkipClosure extends TestCase
{
    private function prepareUserMock(SomeUser $user): void
    {
        $callback = function ($user) {
            $user->expects($this->once());
        };
    }
}"#,
        );
    }
}
