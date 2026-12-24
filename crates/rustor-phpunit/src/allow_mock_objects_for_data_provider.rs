//! Marks a test case `#[AllowMockObjectsWithoutExpectations]` when a
//! data-provided test configures a mock with `->method()` but sets no
//! `expects()` on it, which PHPUnit 12.5 reports.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Node, StmtClass};
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classmember;
use rustor_base::rule::internal::nodeutil::{has_attribute, identifier_name};
use rustor_base::rule::internal::nodewalk::{inspect_mut, token_text};
use rustor_base::rule::internal::phpunit::{
    ALLOW_MOCK_OBJECTS_WITHOUT_EXPECTATIONS_ATTRIBUTE, TestClasses, add_class_attribute, call_name,
    call_positional_arguments, inspect_local_scope, is_test_case_call, is_test_method, method_statements,
    variable_name,
};

const DATA_PROVIDER_ATTRIBUTE: &str = "PHPUnit\\Framework\\Attributes\\DataProvider";

/// The calls setting a parameter rule, an expectation PHPUnit counts.
const PARAMETERS_RULE_METHODS: [&str; 5] = [
    "with",
    "withAnyParameters",
    "withParameterSetsInOrder",
    "withParameterSetsInAnyOrder",
    "withParameterSetsInPartialOrder",
];

/// Ports Rector's AllowMockObjectsForDataProviderRector. Attributes need PHP 8.
pub struct AllowMockObjectsForDataProvider {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
}

impl AllowMockObjectsForDataProvider {
    pub fn new() -> Self {
        AllowMockObjectsForDataProvider {
            php_version: None,
            class_registry: None,
        }
    }

    pub fn with_version(php_version: Version) -> Self {
        AllowMockObjectsForDataProvider {
            php_version: Some(php_version),
            class_registry: None,
        }
    }

    /// Judges test cases by the project-wide class hierarchy.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Default for AllowMockObjectsForDataProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl Rule for AllowMockObjectsForDataProvider {
    fn name(&self) -> &'static str {
        "allow-mock-objects-for-data-provider"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 0)))
        {
            return false;
        }
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            if !test_classes.is_test_case(class) {
                return true;
            }
            if has_attribute(
                class.attr_groups.as_deref().unwrap_or_default(),
                ALLOW_MOCK_OBJECTS_WITHOUT_EXPECTATIONS_ATTRIBUTE,
            ) {
                return true;
            }
            if has_data_provider_test_with_expectless_mock(class) {
                add_class_attribute(arena, class, ALLOW_MOCK_OBJECTS_WITHOUT_EXPECTATIONS_ATTRIBUTE);
                changed = true;
            }
            true
        });
        changed
    }
}

fn has_data_provider_test_with_expectless_mock(class: &StmtClass<'_>) -> bool {
    let set_up = classmember::methods(class)
        .into_iter()
        .find(|method| identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("setUp")));
    class.stmts.iter().flatten().any(|statement| {
        let Node::StmtClassMethod(method) = statement else {
            return false;
        };
        is_test_method(method)
            && has_attribute(
                method.attr_groups.as_deref().unwrap_or_default(),
                DATA_PROVIDER_ATTRIBUTE,
            )
            && has_method_call_without_expects(method_statements(method), set_up.map(method_statements))
    })
}

/// Finds a `$x->method()` straight on a variable or property, not on an
/// `expects()` chain, with no expectation configured on the same mock - in the
/// test or, for a property, in setUp(); a variable only ever assigned a
/// createStub() needs no expectations and is passed over.
fn has_method_call_without_expects(statements: &[Node<'_>], set_up: Option<&[Node<'_>]>) -> bool {
    let stubs = stub_only_variables(statements);
    let calls = method_calls(statements);
    let set_up_calls = set_up.map(method_calls).unwrap_or_default();
    calls.iter().any(|&node| {
        let Node::ExprMethodCall(call) = node else {
            return false;
        };
        let Some(mock) = call.var.as_ref() else {
            return false;
        };
        if !call_name(node).is_some_and(|name| name.eq_ignore_ascii_case("method"))
            || matches!(mock, Node::ExprMethodCall(_))
        {
            return false;
        }
        if has_expectation(node, mock, &calls, statements) {
            return false;
        }
        if matches!(mock, Node::ExprPropertyFetch(_))
            && let Some(set_up) = set_up
            && has_expectation(node, mock, &set_up_calls, set_up)
        {
            return false;
        }
        !variable_name(mock).is_some_and(|name| stubs.contains(name))
    })
}

/// The method calls of the statements, in their own variable scope.
fn method_calls<'t, 'a>(statements: &'t [Node<'a>]) -> Vec<&'t Node<'a>> {
    let mut calls = Vec::new();
    inspect_local_scope(statements, &mut |node| {
        if matches!(node, Node::ExprMethodCall(_)) {
            calls.push(node);
        }
    });
    calls
}

/// Whether one of the calls configures an expectation on the mock the `->method()` call is on, a variable not
/// assigned again in between.
fn has_expectation(method_call: &Node<'_>, mock: &Node<'_>, calls: &[&Node<'_>], statements: &[Node<'_>]) -> bool {
    let mock_text = token_text(mock);
    calls.iter().any(|&call| {
        is_expectation_call(call)
            && token_text(chain_root(call)) == mock_text
            && (!matches!(mock, Node::ExprVariable(_))
                || assign_position(&mock_text, method_call, statements)
                    == assign_position(&mock_text, call, statements))
    })
}

/// Whether the call sets a parameter rule like `->with()`, or an `->expects()` other than `$this->any()`.
fn is_expectation_call(call: &Node<'_>) -> bool {
    let Some(name) = call_name(call) else {
        return false;
    };
    if PARAMETERS_RULE_METHODS
        .iter()
        .any(|method| name.eq_ignore_ascii_case(method))
    {
        return true;
    }
    if !name.eq_ignore_ascii_case("expects") {
        return false;
    }
    let arguments = call_positional_arguments(call).unwrap_or_default();
    let first = arguments.first().and_then(|argument| argument.expr.as_ref());
    !first.is_some_and(|first| {
        matches!(first, Node::ExprMethodCall(_) | Node::ExprStaticCall(_))
            && call_name(first).is_some_and(|name| name.eq_ignore_ascii_case("any"))
    })
}

/// The variable or property a call chain starts from.
fn chain_root<'t, 'a>(call: &'t Node<'a>) -> &'t Node<'a> {
    let mut expr = call;
    while let Node::ExprMethodCall(typed) = expr {
        let Some(var) = typed.var.as_ref() else {
            break;
        };
        expr = var;
    }
    expr
}

/// The start of the last assignment to the variable that ends before the call starts.
fn assign_position(variable: &str, call: &Node<'_>, statements: &[Node<'_>]) -> Option<i32> {
    let call_start = call.position()?.start_pos;
    let mut last = None;
    inspect_local_scope(statements, &mut |node| {
        if let Node::ExprAssign(assign) = node
            && assign.var.as_ref().is_some_and(|var| token_text(var) == variable)
            && let Some(position) = node.position()
            && position.end_pos < call_start
        {
            last = last.max(Some(position.start_pos));
        }
    });
    last
}

/// The variables whose every assignment in the scope is a createStub() or
/// createConfiguredStub() call on the test case.
fn stub_only_variables<'a>(statements: &[Node<'a>]) -> HashSet<&'a str> {
    let mut stubs = HashSet::new();
    let mut other = HashSet::new();
    inspect_local_scope(statements, &mut |node| {
        let Node::ExprAssign(assign) = node else {
            return;
        };
        let Some(name) = assign.var.as_ref().and_then(variable_name) else {
            return;
        };
        if assign.expr.as_ref().is_some_and(is_create_stub_call) {
            stubs.insert(name);
        } else {
            other.insert(name);
        }
    });
    stubs.retain(|name| !other.contains(name));
    stubs
}

fn is_create_stub_call(expr: &Node<'_>) -> bool {
    is_test_case_call(expr, true)
        && call_name(expr).is_some_and(|name| {
            name.eq_ignore_ascii_case("createStub") || name.eq_ignore_ascii_case("createConfiguredStub")
        })
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::AllowMockObjectsForDataProvider;
    use rustor_base::testing::assert_rule;

    #[test]
    fn adds_the_attribute_for_a_data_provided_test_configuring_a_mock_without_expects() {
        let source = r"<?php

namespace App\Tests;

use PHPUnit\Framework\Attributes\DataProvider;
use PHPUnit\Framework\TestCase;

/**
 * Some test.
 */
final class SomeClass extends TestCase
{
    #[DataProvider('someDataProvider')]
    public function test()
    {
        $someMock = $this->createMock(\stdClass::class);
        $someMock->method('some')->willReturn(true);
    }
}";
        assert_rule(
            &AllowMockObjectsForDataProvider::with_version(Version::new(8, 2)),
            source,
            r"<?php

namespace App\Tests;

use PHPUnit\Framework\Attributes\DataProvider;
use PHPUnit\Framework\TestCase;

/**
 * Some test.
 */
#[\PHPUnit\Framework\Attributes\AllowMockObjectsWithoutExpectations]
final class SomeClass extends TestCase
{
    #[DataProvider('someDataProvider')]
    public function test()
    {
        $someMock = $this->createMock(\stdClass::class);
        $someMock->method('some')->willReturn(true);
    }
}",
        );
    }

    #[test]
    fn skips_a_test_with_expects() {
        let source = r"<?php
use PHPUnit\Framework\Attributes\DataProvider;
final class SkipWithExpects extends TestCase
{
    #[DataProvider('someDataProvider')]
    public function test()
    {
        $someMock = $this->createMock(\stdClass::class);
        $someMock->expects($this->once())->method('some')->willReturn(true);
    }
}";
        assert_rule(
            &AllowMockObjectsForDataProvider::with_version(Version::new(8, 2)),
            source,
            source,
        );
    }

    #[test]
    fn skips_a_test_without_a_data_provider() {
        let source = r"<?php
final class SkipWithoutDataProvider extends TestCase
{
    public function test()
    {
        $someMock = $this->createMock(\stdClass::class);
        $someMock->method('some')->willReturn(true);
    }
}";
        assert_rule(
            &AllowMockObjectsForDataProvider::with_version(Version::new(8, 2)),
            source,
            source,
        );
    }

    #[test]
    fn skips_a_stub() {
        let source = r"<?php
use PHPUnit\Framework\Attributes\DataProvider;
final class SkipStubOnly extends TestCase
{
    #[DataProvider('someDataProvider')]
    public function test(int $value)
    {
        $someStub = $this->createStub(\Countable::class);
        $someStub->method('count')->willReturn($value);
    }
}";
        assert_rule(
            &AllowMockObjectsForDataProvider::with_version(Version::new(8, 2)),
            source,
            source,
        );
    }

    #[test]
    fn skips_a_mock_with_an_expectation_elsewhere() {
        let source = r"<?php
use PHPUnit\Framework\Attributes\DataProvider;
final class SkipMockWithExpectations extends TestCase
{
    #[DataProvider('provideTrue')]
    public function testCheck(bool $isTrue): void
    {
        $demoMock = $this->createMock(\stdClass::class);
        $demoMock->expects($this->once())->method('run');
        $demoMock->method('isTrue')->willReturn(false);

        $withMock = $this->createMock(\stdClass::class);
        $withMock->method('isTrue')->withAnyParameters()->willReturn(false);
    }
}";
        assert_rule(
            &AllowMockObjectsForDataProvider::with_version(Version::new(8, 2)),
            source,
            source,
        );
    }

    #[test]
    fn skips_a_property_mock_with_an_expectation_in_set_up() {
        let source = r"<?php
use PHPUnit\Framework\Attributes\DataProvider;
final class SkipPropertyMock extends TestCase
{
    protected function setUp(): void
    {
        $this->demoMock = $this->createMock(\stdClass::class);
        $this->demoMock->expects($this->once())->method('run');
    }

    #[DataProvider('provideTrue')]
    public function testCheck(bool $isTrue): void
    {
        $this->demoMock->method('isTrue')->willReturn($isTrue);
    }
}";
        assert_rule(
            &AllowMockObjectsForDataProvider::with_version(Version::new(8, 2)),
            source,
            source,
        );
    }

    #[test]
    fn adds_the_attribute_for_an_any_expectation_or_a_reassigned_mock() {
        let source = r"<?php
use PHPUnit\Framework\Attributes\DataProvider;
final class SomeTest extends TestCase
{
    #[DataProvider('provideTrue')]
    public function testCheck(bool $isTrue): void
    {
        $demoMock = $this->createMock(\stdClass::class);
        $demoMock->expects($this->once())->method('run');
        $demoMock = $this->createMock(\stdClass::class);
        $demoMock->method('isTrue')->willReturn(false);
    }
}";
        assert_rule(
            &AllowMockObjectsForDataProvider::with_version(Version::new(8, 2)),
            source,
            &source.replace(
                "final class SomeTest",
                "#[\\PHPUnit\\Framework\\Attributes\\AllowMockObjectsWithoutExpectations]\nfinal class SomeTest",
            ),
        );
    }

    #[test]
    fn skips_a_dynamic_method_call() {
        let source = r"<?php
use PHPUnit\Framework\Attributes\DataProvider;
final class SkipDynamicMethodCall extends TestCase
{
    #[DataProvider('methodNameProvider')]
    public function testUnusableMethods(string $method): void
    {
        $sut = new \stdClass();
        $sut->$method();
    }
}";
        assert_rule(
            &AllowMockObjectsForDataProvider::with_version(Version::new(8, 2)),
            source,
            source,
        );
    }

    #[test]
    fn skips_a_class_already_carrying_the_attribute() {
        let source = r"<?php
use PHPUnit\Framework\Attributes\AllowMockObjectsWithoutExpectations;
use PHPUnit\Framework\Attributes\DataProvider;
#[AllowMockObjectsWithoutExpectations]
final class SkipFilled extends TestCase
{
    #[DataProvider('someDataProvider')]
    public function test()
    {
        $someMock = $this->createMock(\stdClass::class);
        $someMock->method('some');
    }
}";
        assert_rule(
            &AllowMockObjectsForDataProvider::with_version(Version::new(8, 2)),
            source,
            source,
        );
    }

    #[test]
    fn skips_php_7() {
        let source = r"<?php
final class SkipPhp7 extends TestCase
{
    /** @dataProvider someDataProvider */
    public function test()
    {
        $someMock = $this->createMock(\stdClass::class);
        $someMock->method('some');
    }
}";
        assert_rule(
            &AllowMockObjectsForDataProvider::with_version(Version::new(7, 4)),
            source,
            source,
        );
    }
}
