//! Adds `$this->assertInstanceOf(Foo::class, $foo)` before a test first calls a
//! method on a variable that holds `?Foo`, so a null fails the test with a clear
//! message rather than a call on null. Only a variable assigned once from a
//! `$this` method of the class declaring a nullable class return type counts, or
//! from a method of an already asserted variable's class that the project
//! declares with a nullable class return type.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Arena, Node, StmtClass, Vec};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;
use php_parser::{Config, parse};

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier_name};
use rustor_base::rule::internal::nodewalk::{clone, indentation, inspect, inspect_mut, set_leading_trivia, token_text};
use rustor_base::rule::internal::phpunit::{AddedAsserts, assign_count, extends_test_case, variable_name};
use rustor_base::rule::internal::tokens;

/// Types that are no class, so a nullable one has nothing to assert.
const BUILTIN_TYPES: [&str; 17] = [
    "null", "mixed", "void", "never", "false", "true", "bool", "int", "float", "string", "array", "iterable",
    "callable", "object", "self", "static", "parent",
];

/// Asserts the instance of nullable objects before calling methods on them.
#[derive(Default)]
pub struct AddInstanceofAssertForNullableInstance {
    collector: Option<Arc<Collector>>,
}

impl AddInstanceofAssertForNullableInstance {
    pub fn new() -> Self {
        Self::default()
    }

    /// Also reads the return types of methods declared in other files, for a
    /// call on an asserted variable.
    pub fn with_collector(collector: Arc<Collector>) -> Self {
        AddInstanceofAssertForNullableInstance {
            collector: Some(collector),
        }
    }
}

impl Rule for AddInstanceofAssertForNullableInstance {
    fn name(&self) -> &'static str {
        "add-instanceof-assert-for-nullable-instance"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClass(class) = node
                && extends_test_case(class)
            {
                self.refactor_class(context.arena, class, &mut changed);
            }
            true
        });
        changed
    }
}

/// Maps a variable name to the class it holds, fully qualified.
type Classes = HashMap<String, String>;

impl AddInstanceofAssertForNullableInstance {
    fn refactor_class<'a>(&self, arena: &'a Arena, class: &mut StmtClass<'a>, changed: &mut bool) {
        let nullable_methods = nullable_methods(class);
        if nullable_methods.is_empty() {
            return;
        }
        for statement in class.stmts.iter_mut().flatten() {
            let Node::StmtClassMethod(method) = statement else {
                continue;
            };
            if has_modifier(method, "static") {
                continue;
            }
            let Some(body @ Node::StmtStmtList(_)) = &mut method.stmt else {
                continue;
            };
            // the inserted asserts assign nothing, so the original body counts the same
            let original = clone(arena, body);
            let seeds = Seeds {
                body: &original,
                nullable_methods: &nullable_methods,
                collector: self.collector.as_deref(),
            };
            if let Node::StmtStmtList(list) = body {
                add_asserts_to(arena, &mut list.stmts, &seeds, changed);
            }
            inspect_mut(body, &mut |node| match node {
                Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtClass(_) | Node::StmtFunction(_) => false,
                Node::StmtForeach(foreach) => {
                    if let Some(Node::StmtStmtList(list)) = &mut foreach.stmt {
                        add_asserts_to(arena, &mut list.stmts, &seeds, changed);
                    }
                    true
                }
                _ => true,
            });
        }
    }
}

/// Maps, lowercased, the class methods declaring a nullable class return type
/// to that class, fully qualified.
fn nullable_methods(class: &StmtClass<'_>) -> HashMap<String, String> {
    let mut methods = HashMap::new();
    for statement in class.stmts.iter().flatten() {
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        let Some(name) = identifier_name(method.name.as_ref()) else {
            continue;
        };
        if let Some(class_name) = method.return_type.as_ref().and_then(nullable_class) {
            methods.insert(name.to_lowercase(), class_name);
        }
    }
    methods
}

/// Reads `?Foo`, `Foo|null` or `null|Foo`.
fn nullable_class(return_type: &Node<'_>) -> Option<String> {
    match return_type {
        Node::Nullable(nullable) => class_name(nullable.expr.as_ref()?),
        Node::Union(union) => {
            let [first, second] = union.types.as_deref()? else {
                return None;
            };
            if token_text(first).eq_ignore_ascii_case("null") {
                return class_name(second);
            }
            if token_text(second).eq_ignore_ascii_case("null") {
                return class_name(first);
            }
            None
        }
        _ => None,
    }
}

fn class_name(type_node: &Node<'_>) -> Option<String> {
    if !matches!(
        type_node,
        Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_)
    ) {
        return None;
    }
    if BUILTIN_TYPES.contains(&token_text(type_node).to_lowercase().as_str()) {
        return None;
    }
    let resolved = resolved_name(type_node).filter(|resolved| !resolved.is_empty())?;
    Some(resolved.strip_prefix('\\').unwrap_or(resolved).to_string())
}

/// What tells a variable holds a nullable value.
struct Seeds<'s, 'a> {
    body: &'s Node<'a>,
    nullable_methods: &'s HashMap<String, String>,
    collector: Option<&'s Collector>,
}

fn add_asserts_to<'a>(
    arena: &'a Arena,
    statements: &mut Option<Vec<'a, Node<'a>>>,
    seeds: &Seeds<'_, 'a>,
    changed: &mut bool,
) {
    if let Some(list) = statements.take() {
        *statements = Some(add_asserts(arena, list, seeds, changed));
    }
}

/// Walks a statement list made only of expression statements, as Rector
/// requires, and inserts the assertion before the first statement calling a
/// method on each nullable variable.
fn add_asserts<'a>(
    arena: &'a Arena,
    statements: Vec<'a, Node<'a>>,
    seeds: &Seeds<'_, 'a>,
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
    let mut asserted = Classes::new();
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
        if let Some(name) = asserted_instance_name(expr) {
            pending.remove(name);
            result.push(statement);
            continue;
        }
        for name in called_variables(expr) {
            let Some(class_name) = pending.remove(&name) else {
                continue;
            };
            if let Some(assert) = assert_instance_of(arena, &class_name, &name, &statement) {
                result.push(assert);
                *changed = true;
                added.add(&name, &class_name);
                asserted.insert(name, class_name);
            }
        }

        // the variable holds the nullable value from the next statement on
        let seed = nullable_seed(expr, seeds, &asserted);
        added.forget_assigned(&statement);
        result.push(statement);
        if let Some((name, class_name)) = seed
            && assign_count(seeds.body, &name) == Some(1)
        {
            pending.insert(name, class_name);
        }
    }
    result
}

/// Matches `$name = $this->method()` where the method returns a nullable
/// class, or `$name = $other->method()` on an asserted variable whose class
/// declares the method with a nullable class return type.
fn nullable_seed(expr: &Node<'_>, seeds: &Seeds<'_, '_>, asserted: &Classes) -> Option<(String, String)> {
    let Node::ExprAssign(assign) = expr else {
        return None;
    };
    let name = variable_name(assign.var.as_ref()?).filter(|name| *name != "this")?;
    let Some(Node::ExprMethodCall(call)) = &assign.expr else {
        return None;
    };
    let receiver = variable_name(call.var.as_ref()?)?;
    let method = identifier_name(call.method.as_ref())?;
    let first_class_callable = call.args.iter().flatten().any(|argument| {
        matches!(argument, Node::Argument(argument) if argument.variadic_tkn.is_some() && argument.expr.is_none())
    });
    if first_class_callable {
        return None;
    }
    let class_name = if receiver != "this" {
        declared_nullable_class(seeds.collector, asserted.get(receiver)?, method)?
    } else {
        seeds.nullable_methods.get(&method.to_lowercase())?.clone()
    };
    Some((name.to_string(), class_name))
}

/// Reads the nullable class a project method declares as its return type,
/// `?\Foo`, `\Foo|null` or `null|\Foo`.
fn declared_nullable_class(collector: Option<&Collector>, class_name: &str, method_name: &str) -> Option<String> {
    if class_name.is_empty() {
        return None;
    }
    let method = collector?.method(class_name, method_name)?;
    let return_type = method.return_type.source.as_str();
    let return_type = match return_type.strip_prefix('?') {
        Some(nullable) => nullable,
        None => match return_type.split('|').collect::<std::vec::Vec<_>>().as_slice() {
            [first, second] if first.eq_ignore_ascii_case("null") => second,
            [first, second] if second.eq_ignore_ascii_case("null") => first,
            _ => return None,
        },
    };
    if !return_type.starts_with('\\') || return_type.contains(['&', '(', ')']) {
        return None;
    }
    Some(return_type[1..].to_string())
}

/// The variable of an `assertInstanceOf(X, $name)` call.
fn asserted_instance_name<'a>(expr: &Node<'a>) -> Option<&'a str> {
    let (method, arguments) = match expr {
        Node::ExprMethodCall(call) => (call.method.as_ref(), call.args.as_deref()),
        Node::ExprStaticCall(call) => (call.call.as_ref(), call.args.as_deref()),
        _ => return None,
    };
    let arguments = arguments.unwrap_or_default();
    if !identifier_name(method)?.eq_ignore_ascii_case("assertInstanceOf") || arguments.len() < 2 {
        return None;
    }
    let Node::Argument(argument) = &arguments[1] else {
        return None;
    };
    variable_name(argument.expr.as_ref()?)
}

/// The variables a statement surely calls a method on, in evaluation order -
/// not inside a closure or a branch that may not run.
fn called_variables(expr: &Node<'_>) -> std::vec::Vec<String> {
    let mut names = std::vec::Vec::new();
    walk_calls(Some(expr), &mut names);
    names
}

fn walk_calls(node: Option<&Node<'_>>, names: &mut std::vec::Vec<String>) {
    let Some(node) = node else {
        return;
    };
    inspect(node, &mut |child| match child {
        Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtClass(_) => false,
        Node::ExprTernary(typed) => {
            walk_calls(typed.cond.as_ref(), names);
            false
        }
        Node::ExprBinaryCoalesce(typed) => {
            walk_calls(typed.left.as_ref(), names);
            false
        }
        Node::ExprBinaryBooleanAnd(typed) => {
            walk_calls(typed.left.as_ref(), names);
            false
        }
        Node::ExprBinaryBooleanOr(typed) => {
            walk_calls(typed.left.as_ref(), names);
            false
        }
        Node::ExprBinaryLogicalAnd(typed) => {
            walk_calls(typed.left.as_ref(), names);
            false
        }
        Node::ExprBinaryLogicalOr(typed) => {
            walk_calls(typed.left.as_ref(), names);
            false
        }
        Node::ExprMatch(typed) => {
            walk_calls(typed.expr.as_ref(), names);
            false
        }
        Node::ExprMethodCall(typed) => {
            if let Some(name) = typed.var.as_ref().and_then(variable_name)
                && name != "this"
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
    fn skips_a_call_on_a_property() {
        let source = r#"<?php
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
        $expected = new DateTime($value);
        $result = $this->type->marshal($value);
        $this->assertEquals('UTC', $result->getTimezone()->getName());
        $this->assertEquals($expected, $result->addHours(2));
    }
}"#;
        check(source, source);
    }
}
