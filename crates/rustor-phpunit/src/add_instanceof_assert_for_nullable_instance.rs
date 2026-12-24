//! Adds `$this->assertInstanceOf(Foo::class, $foo)` before a test first calls a
//! method on a variable assigned a method call returning `?Foo`, so a null fails
//! the test with a clear message rather than a call on null. Each assignment is
//! asserted once.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Arena, Node, StmtClassMethod, Vec};
use php_parser::version::Version;
use php_parser::{Config, parse};

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::flow::{Atom, TypeMap};
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier_name};
use rustor_base::rule::internal::nodewalk::{indentation, inspect, inspect_mut, set_leading_trivia};
use rustor_base::rule::internal::phpunit::{AddedAsserts, TestClasses, variable_name};
use rustor_base::rule::internal::tokens;

/// Asserts the instance of nullable objects before calling methods on them.
#[derive(Default)]
pub struct AddInstanceofAssertForNullableInstance {
    collector: Option<Arc<Collector>>,
    class_registry: Option<Arc<Registry>>,
}

impl AddInstanceofAssertForNullableInstance {
    pub fn new() -> Self {
        Self::default()
    }

    /// Also reads the return types of methods declared in other files.
    pub fn with_collector(collector: Arc<Collector>) -> Self {
        AddInstanceofAssertForNullableInstance {
            collector: Some(collector),
            class_registry: None,
        }
    }

    /// Judges test cases by the project-wide class hierarchy.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for AddInstanceofAssertForNullableInstance {
    fn name(&self) -> &'static str {
        "add-instanceof-assert-for-nullable-instance"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let types = context.types(root, self.collector.as_deref());
        let mut changed = false;
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        test_classes.each_test_method_mut(root, &mut |node| {
            if let Node::StmtClassMethod(method) = node
                && !has_modifier(method, "static")
            {
                refactor_method(context.arena, method, &types, &mut changed);
            }
        });
        changed
    }
}

/// Maps a variable name to the class it holds, fully qualified.
type Classes = HashMap<String, String>;

fn refactor_method<'a>(arena: &'a Arena, method: &mut StmtClassMethod<'a>, types: &TypeMap, changed: &mut bool) {
    let Some(body @ Node::StmtStmtList(_)) = &mut method.stmt else {
        return;
    };
    if let Node::StmtStmtList(list) = body {
        add_asserts_to(arena, &mut list.stmts, types, changed);
    }
    inspect_mut(body, &mut |node| match node {
        Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtClass(_) | Node::StmtFunction(_) => false,
        Node::StmtForeach(foreach) => {
            if let Some(Node::StmtStmtList(list)) = &mut foreach.stmt {
                add_asserts_to(arena, &mut list.stmts, types, changed);
            }
            true
        }
        _ => true,
    });
}

/// The class of a `Foo|null` type.
fn nullable_class(types: &TypeMap, expr: &Node<'_>) -> Option<String> {
    match types.get(expr)?.atoms() {
        [Atom::Null, Atom::Class(class_name)] | [Atom::Class(class_name), Atom::Null] => Some(class_name.to_string()),
        _ => None,
    }
}

fn add_asserts_to<'a>(
    arena: &'a Arena,
    statements: &mut Option<Vec<'a, Node<'a>>>,
    types: &TypeMap,
    changed: &mut bool,
) {
    if let Some(list) = statements.take() {
        *statements = Some(add_asserts(arena, list, types, changed));
    }
}

/// Walks a statement list made only of expression statements, as Rector
/// requires, and inserts the assertion before the first statement calling a
/// method on each nullable variable since its assignment.
fn add_asserts<'a>(
    arena: &'a Arena,
    statements: Vec<'a, Node<'a>>,
    types: &TypeMap,
    changed: &mut bool,
) -> Vec<'a, Node<'a>> {
    if statements.len() < 2
        || !statements
            .iter()
            .all(|statement| matches!(statement, Node::StmtExpression(_)))
    {
        return statements;
    }

    let mut pending = Classes::new();
    let mut added = AddedAsserts::default();
    let mut result = Vec::with_capacity_in(statements.len(), arena);
    for statement in statements {
        if added.is_redundant(&statement) {
            *changed = true;
            continue;
        }
        let Node::StmtExpression(expression) = &statement else {
            result.push(statement);
            continue;
        };
        let Some(expr) = expression.expr.as_ref() else {
            result.push(statement);
            continue;
        };
        if let Some(name) = narrowed_name(expr) {
            pending.remove(name);
            result.push(statement);
            continue;
        }
        let mut asserts = std::vec::Vec::new();
        for name in called_variables(expr, types) {
            if let Some(class_name) = pending.remove(&name) {
                asserts.push((name, class_name));
            }
        }

        // a write replaces what the variable held, so each assignment is asserted once
        if let Node::ExprAssign(assign) = expr
            && let Some(name) = assign.var.as_ref().and_then(variable_name)
        {
            pending.remove(name);
            if let Some(class_name) = nullable_seed(assign.expr.as_ref(), types) {
                pending.insert(name.to_string(), class_name);
            }
        }
        for (name, class_name) in asserts {
            if let Some(assert) = assert_instance_of(arena, &class_name, &name, &statement) {
                result.push(assert);
                *changed = true;
                added.add(&name, &class_name);
            }
        }
        added.forget_assigned(&statement);
        result.push(statement);
    }
    result
}

/// The class of a method call returning `Foo|null`.
fn nullable_seed(value: Option<&Node<'_>>, types: &TypeMap) -> Option<String> {
    let call @ Node::ExprMethodCall(_) = value? else {
        return None;
    };
    nullable_class(types, call)
}

/// The variable an assert narrows to a non-null object, as PHPStan does:
/// `assertInstanceOf(X, $name)`, `assertNotNull($name)`, or
/// `assertSame('value', $name?->method())` with an expected value that is
/// never null, so the nullsafe chain and its variable are not null either.
fn narrowed_name<'a>(expr: &Node<'a>) -> Option<&'a str> {
    let (method, arguments) = match expr {
        Node::ExprMethodCall(call) => (call.method.as_ref(), call.args.as_deref()),
        Node::ExprStaticCall(call) => (call.call.as_ref(), call.args.as_deref()),
        _ => return None,
    };
    let arguments = arguments.unwrap_or_default();
    let argument = |index: usize| match arguments.get(index) {
        Some(Node::Argument(argument)) if argument.name.is_none() => argument.expr.as_ref(),
        _ => None,
    };
    let method = identifier_name(method)?;
    if method.eq_ignore_ascii_case("assertInstanceOf") {
        return variable_name(argument(1)?);
    }
    if method.eq_ignore_ascii_case("assertNotNull") {
        return variable_name(argument(0)?);
    }
    if (method.eq_ignore_ascii_case("assertSame") || method.eq_ignore_ascii_case("assertEquals"))
        && is_never_null(argument(0)?)
    {
        return nullsafe_root(argument(1)?);
    }
    None
}

/// A literal or a `Foo::class` constant, which is never null.
fn is_never_null(expr: &Node<'_>) -> bool {
    match expr {
        Node::ScalarString(_) | Node::ScalarLnumber(_) | Node::ScalarDnumber(_) => true,
        Node::ExprClassConstFetch(fetch) => {
            identifier_name(fetch.r#const.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("class"))
        }
        _ => false,
    }
}

/// The variable a `$name?->method()` or `$name?->property` chain starts on.
fn nullsafe_root<'a>(expr: &Node<'a>) -> Option<&'a str> {
    match expr {
        Node::ExprNullsafeMethodCall(call) => variable_name(call.var.as_ref()?),
        Node::ExprNullsafePropertyFetch(fetch) => variable_name(fetch.var.as_ref()?),
        _ => None,
    }
}

/// The variables a statement surely calls a method on, in evaluation order -
/// not inside a closure or a branch that may not run.
fn called_variables(expr: &Node<'_>, types: &TypeMap) -> std::vec::Vec<String> {
    let mut names = std::vec::Vec::new();
    walk_calls(Some(expr), types, &mut names);
    names
}

fn walk_calls(node: Option<&Node<'_>>, types: &TypeMap, names: &mut std::vec::Vec<String>) {
    let Some(node) = node else {
        return;
    };
    inspect(node, &mut |child| match child {
        Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtClass(_) => false,
        Node::ExprTernary(typed) => {
            walk_calls(typed.cond.as_ref(), types, names);
            false
        }
        Node::ExprBinaryCoalesce(typed) => {
            walk_calls(typed.left.as_ref(), types, names);
            false
        }
        Node::ExprBinaryBooleanAnd(typed) => {
            walk_calls(typed.left.as_ref(), types, names);
            false
        }
        Node::ExprBinaryBooleanOr(typed) => {
            walk_calls(typed.left.as_ref(), types, names);
            false
        }
        Node::ExprBinaryLogicalAnd(typed) => {
            walk_calls(typed.left.as_ref(), types, names);
            false
        }
        Node::ExprBinaryLogicalOr(typed) => {
            walk_calls(typed.left.as_ref(), types, names);
            false
        }
        Node::ExprMatch(typed) => {
            walk_calls(typed.expr.as_ref(), types, names);
            false
        }
        Node::ExprMethodCall(typed) => {
            if let Some(var) = typed.var.as_ref()
                && let Some(name) = variable_name(var)
                && name != "this"
                && nullable_class(types, var).is_some()
            {
                names.push(name.to_string());
            }
            true
        }
        _ => true,
    });
}

/// Builds `$this->assertInstanceOf(\Foo::class, $name);` on its own line ahead
/// of the statement.
fn assert_instance_of<'a>(arena: &'a Arena, class_name: &str, name: &str, statement: &Node<'a>) -> Option<Node<'a>> {
    let code = arena.alloc_str(&format!(
        "<?php $this->assertInstanceOf(\\{class_name}::class, ${name});"
    ));
    let config = Config {
        version: Some(Version::new(8, 4)),
    };
    let parsed = parse(arena, code.as_bytes(), config).ok()?;
    if !parsed.errors.is_empty() {
        return None;
    }
    let Some(Node::Root(root)) = parsed.root else {
        return None;
    };
    let mut statements = root.stmts.take()?;
    if statements.len() != 1 {
        return None;
    }
    let mut assert = statements.pop()?;
    set_leading_trivia(
        arena,
        &mut assert,
        tokens::whitespace(arena, &format!("\n{}", indentation(statement))),
    );
    Some(assert)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::ast::Arena;
    use php_parser::version::Version;
    use php_parser::visitor::nsresolver::resolve_names;
    use php_parser::{Config, parse};

    use super::AddInstanceofAssertForNullableInstance;
    use rustor_base::classsignature::Collector;
    use rustor_base::testing::assert_rule;

    /// Applies the rule with a collector that read the source itself.
    fn check(source: &str, expected: &str) {
        let mut collector = Collector::new();
        let arena = Arena::new();
        let config = Config {
            version: Some(Version::new(8, 3)),
        };
        let mut root = parse(&arena, source.as_bytes(), config)
            .expect("supported version")
            .root
            .expect("root");
        resolve_names(&arena, &mut root);
        collector.collect(&root);
        let rule = AddInstanceofAssertForNullableInstance::with_collector(Arc::new(collector));
        assert_rule(&rule, source, expected);
    }

    #[test]
    fn nested_nullable_from_an_asserted_variable() {
        check(
            r#"<?php

namespace App;

use PHPUnit\Framework\TestCase;

final class Nested
{
    public function number(): int
    {
        return 1;
    }
}

final class Parent_
{
    public function nested(): ?Nested
    {
        return null;
    }
}

final class SomeTest extends TestCase
{
    public function test(): void
    {
        $parent = $this->parent();
        $nested = $parent->nested();
        $this->assertSame(1, $nested->number());
    }

    private function parent(): ?Parent_
    {
        return null;
    }
}"#,
            r#"<?php

namespace App;

use PHPUnit\Framework\TestCase;

final class Nested
{
    public function number(): int
    {
        return 1;
    }
}

final class Parent_
{
    public function nested(): ?Nested
    {
        return null;
    }
}

final class SomeTest extends TestCase
{
    public function test(): void
    {
        $parent = $this->parent();
        $this->assertInstanceOf(\App\Parent_::class, $parent);
        $nested = $parent->nested();
        $this->assertInstanceOf(\App\Nested::class, $nested);
        $this->assertSame(1, $nested->number());
    }

    private function parent(): ?Parent_
    {
        return null;
    }
}"#,
        );
    }

    #[test]
    fn asserts_the_instance_before_the_first_call_on_a_nullable_object() {
        check(
            r#"<?php
namespace App;

use PHPUnit\Framework\TestCase;

final class CallOnNullable extends TestCase
{
    public function test(): void
    {
        $someObject = $this->getSomeObject();
        $value = $someObject->getSomeMethod();
        $this->assertSame(123, $value);
        $value = $someObject->getSomeMethod();
    }

    private function getSomeObject(): ?SomeClass
    {
        return null;
    }
}"#,
            r#"<?php
namespace App;

use PHPUnit\Framework\TestCase;

final class CallOnNullable extends TestCase
{
    public function test(): void
    {
        $someObject = $this->getSomeObject();
        $this->assertInstanceOf(\App\SomeClass::class, $someObject);
        $value = $someObject->getSomeMethod();
        $this->assertSame(123, $value);
        $value = $someObject->getSomeMethod();
    }

    private function getSomeObject(): ?SomeClass
    {
        return null;
    }
}"#,
        );
    }

    #[test]
    fn asserts_several_nullable_objects_of_one_statement() {
        check(
            r#"<?php
final class MultipleTest extends TestCase
{
    public function test(): void
    {
        $first = $this->getSomeObject();
        $second = $this->getSomeObject();
        $this->assertSame(1, $first->getNumber() + $second->getNumber());
    }

    private function getSomeObject(): SomeClass|null
    {
        return null;
    }
}"#,
            r#"<?php
final class MultipleTest extends TestCase
{
    public function test(): void
    {
        $first = $this->getSomeObject();
        $second = $this->getSomeObject();
        $this->assertInstanceOf(\SomeClass::class, $first);
        $this->assertInstanceOf(\SomeClass::class, $second);
        $this->assertSame(1, $first->getNumber() + $second->getNumber());
    }

    private function getSomeObject(): SomeClass|null
    {
        return null;
    }
}"#,
        );
    }

    #[test]
    fn skips_an_already_asserted_object() {
        check(
            r#"<?php
final class SkipAssertedTest extends TestCase
{
    public function test(): void
    {
        $someObject = $this->getSomeObject();
        $this->assertInstanceOf(SomeClass::class, $someObject);
        $someObject->run();
    }

    private function getSomeObject(): ?SomeClass
    {
        return null;
    }
}"#,
            r#"<?php
final class SkipAssertedTest extends TestCase
{
    public function test(): void
    {
        $someObject = $this->getSomeObject();
        $this->assertInstanceOf(SomeClass::class, $someObject);
        $someObject->run();
    }

    private function getSomeObject(): ?SomeClass
    {
        return null;
    }
}"#,
        );
    }

    #[test]
    fn skips_an_object_asserted_not_null_by_a_static_call() {
        let source = r#"<?php
final class SkipNarrowedTest extends TestCase
{
    public function test(): void
    {
        $someObject = $this->getSomeObject();
        static::assertNotNull($someObject, 'The object is there');
        $someObject->run();
    }

    private function getSomeObject(): ?SomeClass
    {
        return null;
    }
}"#;
        check(source, source);
    }

    #[test]
    fn skips_an_object_narrowed_by_a_nullsafe_call_in_assert_same() {
        let source = r#"<?php
final class SkipNarrowedTest extends TestCase
{
    public function test(): void
    {
        $someObject = $this->getSomeObject();
        $this->assertSame(SomeClass::class, $someObject?->getName());
        $someObject->run();
    }

    private function getSomeObject(): ?SomeClass
    {
        return null;
    }
}"#;
        check(source, source);
    }

    #[test]
    fn skips_a_nullable_int_and_a_non_nullable_object() {
        check(
            r#"<?php
final class SkipTypesTest extends TestCase
{
    public function test(): void
    {
        $value = $this->getValue();
        $value->getSomeMethod();
        $someObject = $this->getSomeObject();
        $someObject->run();
    }

    private function getValue(): ?int
    {
        return null;
    }

    private function getSomeObject(): SomeClass
    {
        return new SomeClass();
    }
}"#,
            r#"<?php
final class SkipTypesTest extends TestCase
{
    public function test(): void
    {
        $value = $this->getValue();
        $value->getSomeMethod();
        $someObject = $this->getSomeObject();
        $someObject->run();
    }

    private function getValue(): ?int
    {
        return null;
    }

    private function getSomeObject(): SomeClass
    {
        return new SomeClass();
    }
}"#,
        );
    }

    #[test]
    fn skips_a_method_with_a_statement_other_than_an_expression() {
        check(
            r#"<?php
final class SkipWithIfElse extends TestCase
{
    public function test(): void
    {
        $someObject = $this->getSomeObject();
        $value = $someObject->getSomeMethod();
        if ($someObject !== null) {
            $this->assertSame(123, $value);
        }
    }

    private function getSomeObject(): ?SomeClass
    {
        return null;
    }
}"#,
            r#"<?php
final class SkipWithIfElse extends TestCase
{
    public function test(): void
    {
        $someObject = $this->getSomeObject();
        $value = $someObject->getSomeMethod();
        if ($someObject !== null) {
            $this->assertSame(123, $value);
        }
    }

    private function getSomeObject(): ?SomeClass
    {
        return null;
    }
}"#,
        );
    }

    #[test]
    fn skips_a_call_that_may_not_run() {
        check(
            r#"<?php
final class SkipConditionalTest extends TestCase
{
    public function test(): void
    {
        $someObject = $this->getSomeObject();
        $value = $flag ? $someObject->run() : null;
        $callback = fn () => $someObject->run();
    }

    private function getSomeObject(): ?SomeClass
    {
        return null;
    }
}"#,
            r#"<?php
final class SkipConditionalTest extends TestCase
{
    public function test(): void
    {
        $someObject = $this->getSomeObject();
        $value = $flag ? $someObject->run() : null;
        $callback = fn () => $someObject->run();
    }

    private function getSomeObject(): ?SomeClass
    {
        return null;
    }
}"#,
        );
    }

    #[test]
    fn removes_the_same_assert_written_later() {
        check(
            r#"<?php
final class RemoveLaterDuplicatedAssert extends TestCase
{
    public function test(): void
    {
        $someObject = $this->getSomeObject();
        $value = $someObject->getSomeMethod();
        $this->assertInstanceOf(SomeClass::class, $someObject);
        $this->assertInstanceOf(OtherClass::class, $someObject);
        $this->assertSame(123, $someObject->getSomeMethod());
    }

    private function getSomeObject(): ?SomeClass
    {
        return null;
    }
}"#,
            r#"<?php
final class RemoveLaterDuplicatedAssert extends TestCase
{
    public function test(): void
    {
        $someObject = $this->getSomeObject();
        $this->assertInstanceOf(\SomeClass::class, $someObject);
        $value = $someObject->getSomeMethod();
        $this->assertInstanceOf(OtherClass::class, $someObject);
        $this->assertSame(123, $someObject->getSomeMethod());
    }

    private function getSomeObject(): ?SomeClass
    {
        return null;
    }
}"#,
        );
    }

    #[test]
    fn asserts_once_before_several_calls() {
        check(
            r#"<?php
final class DateTimeTypeTest extends TestCase
{
    public function testMarshal(): void
    {
        $expected = new DateTime($value);
        $result = $this->marshal($value);
        $this->assertEquals('UTC', $result->getTimezone()->getName());
        $this->assertEquals($expected, $result->addHours(2));
    }

    private function marshal($value): ?DateTimeInterface
    {
        return null;
    }
}"#,
            r#"<?php
final class DateTimeTypeTest extends TestCase
{
    public function testMarshal(): void
    {
        $expected = new DateTime($value);
        $result = $this->marshal($value);
        $this->assertInstanceOf(\DateTimeInterface::class, $result);
        $this->assertEquals('UTC', $result->getTimezone()->getName());
        $this->assertEquals($expected, $result->addHours(2));
    }

    private function marshal($value): ?DateTimeInterface
    {
        return null;
    }
}"#,
        );
    }

    #[test]
    fn asserts_a_call_on_a_property() {
        check(
            r#"<?php
final class DateType
{
    public function marshal($value): ?\DateTimeInterface
    {
        return null;
    }
}

final class DateTimeTypeTest extends TestCase
{
    private DateType $type;

    public function testMarshal(): void
    {
        $result = $this->type->marshal($value);
        $this->assertEquals('UTC', $result->getTimezone()->getName());
    }
}"#,
            r#"<?php
final class DateType
{
    public function marshal($value): ?\DateTimeInterface
    {
        return null;
    }
}

final class DateTimeTypeTest extends TestCase
{
    private DateType $type;

    public function testMarshal(): void
    {
        $result = $this->type->marshal($value);
        $this->assertInstanceOf(\DateTimeInterface::class, $result);
        $this->assertEquals('UTC', $result->getTimezone()->getName());
    }
}"#,
        );
    }

    #[test]
    fn asserts_once_per_assignment() {
        check(
            r#"<?php
final class ReassignTest extends TestCase
{
    public function test(): void
    {
        $someObject = $this->getSomeObject();
        $value = $someObject->getSomeMethod();
        $this->assertSame(1, $someObject->getSomeMethod());

        $someObject = $this->getSomeObject();
        $this->assertSame(1, $someObject->getSomeMethod());
    }

    private function getSomeObject(): ?SomeClass
    {
        return null;
    }
}"#,
            r#"<?php
final class ReassignTest extends TestCase
{
    public function test(): void
    {
        $someObject = $this->getSomeObject();
        $this->assertInstanceOf(\SomeClass::class, $someObject);
        $value = $someObject->getSomeMethod();
        $this->assertSame(1, $someObject->getSomeMethod());

        $someObject = $this->getSomeObject();
        $this->assertInstanceOf(\SomeClass::class, $someObject);
        $this->assertSame(1, $someObject->getSomeMethod());
    }

    private function getSomeObject(): ?SomeClass
    {
        return null;
    }
}"#,
        );
    }

    #[test]
    fn asserts_a_native_nullable_return_in_a_test_trait() {
        check(
            r#"<?php
namespace App\Tests;

trait InTrait
{
    public function test(\Throwable $e)
    {
        $p = $e->getPrevious();
        $p->getMessage();
    }
}"#,
            r#"<?php
namespace App\Tests;

trait InTrait
{
    public function test(\Throwable $e)
    {
        $p = $e->getPrevious();
        $this->assertInstanceOf(\Throwable::class, $p);
        $p->getMessage();
    }
}"#,
        );
    }

    #[test]
    fn skips_a_non_test_method_of_a_trait_outside_tests() {
        let source = r#"<?php
namespace App;

trait SomeTrait
{
    public function run(\Throwable $e)
    {
        $p = $e->getPrevious();
        $p->getMessage();
    }
}"#;
        check(source, source);
    }
}
