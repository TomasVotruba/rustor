//! Asserts a nullable object before it is passed where null is refused - port of
//! Rector's AddInstanceofAssertForNullableArgumentRector. In a test method (or
//! foreach) body made of expression statements, `$x = $this->find();` with
//! `find(): ?Foo`, followed by `$this->process($x)` with `process(Foo $x)`,
//! gains `$this->assertInstanceOf(\Foo::class, $x);` before the call. Each
//! assignment is asserted once.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{
    Arena, Argument, ExprClassConstFetch, ExprMethodCall, ExprVariable, IntoNode, Node, StmtClassMethod,
    StmtExpression, Vec,
};
use php_parser::token::TokenId;

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::{Collector, Parameter};
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::is_first_class_callable;
use rustor_base::rule::internal::flow::{Atom, Type, TypeMap};
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, identifier, identifier_name, node_id};
use rustor_base::rule::internal::nodewalk::{indentation, inspect, inspect_mut};
use rustor_base::rule::internal::phpunit::{AddedAsserts, TestClasses, call_arguments};
use rustor_base::rule::internal::scope::walk;
use rustor_base::rule::internal::tokens;

/// Start the names of PHPUnit's own checking calls, which take null on purpose.
const ASSERT_PREFIXES: [&str; 7] = [
    "expectNotToPerformAssertions",
    "assert",
    "expectException",
    "setExpectedException",
    "expectOutput",
    "expectUserDeprecationMessage",
    "should",
];

/// Adds the assertions.
#[derive(Default)]
pub struct AddInstanceofAssertForNullableArgument {
    collector: Option<Arc<Collector>>,
    class_registry: Option<Arc<Registry>>,
}

impl AddInstanceofAssertForNullableArgument {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads the methods of the project, which tell what a call returns and takes.
    pub fn with_collector(collector: Arc<Collector>) -> Self {
        AddInstanceofAssertForNullableArgument {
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

impl Rule for AddInstanceofAssertForNullableArgument {
    fn name(&self) -> &'static str {
        "add-instanceof-assert-for-nullable-argument"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let Some(collector) = self.collector.as_deref() else {
            return false;
        };
        let types = context.types(root, Some(collector));
        let parameters = called_parameters(root, context, collector);
        if parameters.is_empty() {
            return false;
        }
        let known = Known {
            types: &types,
            parameters: &parameters,
        };
        let arena = context.arena;
        let mut changed = false;
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        test_classes.each_test_method_mut(root, &mut |node| {
            if let Node::StmtClassMethod(method) = node {
                changed |= refactor_method(arena, method, &known);
            }
        });
        changed
    }
}

/// Whether each parameter refuses null by taking a single class, by the call's identity.
type Parameters = HashMap<usize, std::vec::Vec<bool>>;

/// What the rule reads of the file before changing it.
struct Known<'k> {
    types: &'k TypeMap,
    parameters: &'k Parameters,
}

/// The parameters of every method call to a method the project declares on the proven class of its object.
fn called_parameters(root: &Node<'_>, context: &FileContext<'_>, collector: &Collector) -> Parameters {
    let objects = context.object_types(root, Some(collector));
    let mut parameters = Parameters::new();
    walk(root, &mut |node, scope| {
        let Node::ExprMethodCall(call) = node else {
            return;
        };
        let Some(var) = call.var.as_ref() else {
            return;
        };
        let Some(method_name) = identifier_name(call.method.as_ref()) else {
            return;
        };
        let classes = objects.object_types(var, scope).unwrap_or_default();
        let [class_name] = classes.as_slice() else {
            return;
        };
        if let Some(method) = collector.declared_method(class_name, method_name) {
            parameters.insert(node_id(node), method.params.iter().map(refuses_null).collect());
        }
    });
    parameters
}

/// Whether a parameter takes a single class and no default.
fn refuses_null(parameter: &Parameter) -> bool {
    !parameter.variadic
        && !parameter.has_default
        && Type::parse(&parameter.r#type.source).is_some_and(|known| matches!(known.atoms(), [Atom::Class(_)]))
}

/// The class of a `Foo|null` type.
fn nullable_class(types: &TypeMap, expr: &Node<'_>) -> Option<String> {
    match types.get(expr)?.atoms() {
        [Atom::Null, Atom::Class(class_name)] | [Atom::Class(class_name), Atom::Null] => Some(class_name.to_string()),
        _ => None,
    }
}

/// Whether it changed the method.
fn refactor_method<'a>(arena: &'a Arena, method: &mut StmtClassMethod<'a>, known: &Known<'_>) -> bool {
    let Some(body @ Node::StmtStmtList(_)) = &mut method.stmt else {
        return false;
    };
    let mut changed = false;
    if let Node::StmtStmtList(list) = body
        && let Some(statements) = &mut list.stmts
    {
        changed |= refactor_statements(arena, statements, known);
    }
    inspect_mut(body, &mut |inner| match inner {
        Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtClass(_) => false,
        Node::StmtForeach(foreach) => {
            if let Some(Node::StmtStmtList(list)) = &mut foreach.stmt
                && let Some(statements) = &mut list.stmts
            {
                changed |= refactor_statements(arena, statements, known);
            }
            true
        }
        _ => true,
    });
    changed
}

/// Walks one statement list in order, tracking the nullable object locals
/// assigned in it and asserting one before the first call that passes it where
/// null is refused. Whether it changed the list.
fn refactor_statements<'a>(arena: &'a Arena, statements: &mut Vec<'a, Node<'a>>, known: &Known<'_>) -> bool {
    if statements.len() < 2
        || !statements
            .iter()
            .all(|statement| matches!(statement, Node::StmtExpression(_)))
    {
        return false;
    }
    let mut changed = false;

    let mut nullable: HashMap<String, String> = HashMap::new();
    let mut added = AddedAsserts::default();
    let mut result = Vec::with_capacity_in(statements.len(), arena);
    for statement in std::mem::replace(statements, Vec::new_in(arena)) {
        if added.is_redundant(&statement) {
            changed = true;
            continue;
        }
        let Node::StmtExpression(expression) = &statement else {
            changed = true;
            continue;
        };
        if let Some(name) = asserted_variable(expression) {
            nullable.remove(name);
            result.push(statement);
            continue;
        }
        let matched = match_nullable_argument(&statement, known).and_then(|name| nullable.remove_entry(&name));

        // a write replaces what the variable held
        if let Some(Node::ExprAssign(assign)) = &expression.expr
            && let Some(name) = assign.var.as_ref().and_then(variable_name)
        {
            nullable.remove(name);
            if let Some(call @ Node::ExprMethodCall(_)) = &assign.expr
                && let Some(class_name) = nullable_class(known.types, call)
            {
                nullable.insert(name.to_string(), class_name);
            }
        }
        if let Some((name, class_name)) = matched {
            result.push(assert_instance_of(arena, &class_name, &name, &indentation(&statement)));
            added.add(&name, &class_name);
            changed = true;
        }
        added.forget_assigned(&statement);
        result.push(statement);
    }
    *statements = result;
    changed
}

/// The nullable local the first call in the statement passes where its method takes a single class. The first
/// plain variable argument of a call decides it, as Rector reads it.
fn match_nullable_argument(statement: &Node<'_>, known: &Known<'_>) -> Option<String> {
    let mut matched = None;
    inspect(statement, &mut |node| {
        if matched.is_some() {
            return false;
        }
        let call = match node {
            Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtClass(_) => return false,
            Node::ExprMethodCall(call) => call,
            _ => return true,
        };
        let arguments = call.args.as_deref().unwrap_or_default();
        if is_first_class_callable(arguments) {
            return true;
        }
        if identifier_name(call.method.as_ref()).is_none_or(is_assert_call) {
            return true;
        }
        let parameters = known.parameters.get(&node_id(node));
        for (position, argument) in arguments.iter().enumerate() {
            let Node::Argument(argument) = argument else {
                return true;
            };
            if argument.name.is_some() || argument.variadic_tkn.is_some() {
                return true;
            }
            let Some(variable) = argument.expr.as_ref().filter(|expr| variable_name(expr).is_some()) else {
                continue;
            };
            if nullable_class(known.types, variable).is_none() {
                return true;
            }
            if parameters.and_then(|parameters| parameters.get(position)) != Some(&true) {
                return true;
            }
            matched = variable_name(variable).map(str::to_string);
            return false;
        }
        true
    });
    matched
}

/// $x from an `assertInstanceOf(Foo::class, $x)` statement.
fn asserted_variable<'a>(expression: &StmtExpression<'a>) -> Option<&'a str> {
    let arguments = call_arguments(expression.expr.as_ref()?, &["assertInstanceOf"])?;
    let Some(Node::Argument(argument)) = arguments.get(1) else {
        return None;
    };
    argument.expr.as_ref().and_then(variable_name)
}

/// Builds `$this->assertInstanceOf(\Foo::class, $x);` on its own line.
fn assert_instance_of<'a>(arena: &'a Arena, class_name: &str, variable: &str, indent: &str) -> Node<'a> {
    let this = new_variable(arena, "$this", tokens::whitespace(arena, &format!("\n{indent}")));
    let class_constant = ExprClassConstFetch {
        class: Some(fully_qualified_name(arena, class_name, None)),
        double_colon_tkn: Some(tokens::token(arena, TokenId::T_PAAMAYIM_NEKUDOTAYIM, "::")),
        r#const: Some(identifier(arena, TokenId::T_CLASS, "class")),
        ..Default::default()
    }
    .node(arena);
    let mut args = Vec::new_in(arena);
    for expr in [
        class_constant,
        new_variable(arena, variable, tokens::whitespace(arena, " ")),
    ] {
        args.push(
            Argument {
                expr: Some(expr),
                ..Default::default()
            }
            .node(arena),
        );
    }
    let mut separators = Vec::new_in(arena);
    separators.push(tokens::char_token(arena, b','));
    let call = ExprMethodCall {
        var: Some(this),
        object_operator_tkn: Some(tokens::token(arena, TokenId::T_OBJECT_OPERATOR, "->")),
        method: Some(identifier(arena, TokenId::T_STRING, "assertInstanceOf")),
        open_parenthesis_tkn: Some(tokens::char_token(arena, b'(')),
        args: Some(args),
        separator_tkns: Some(separators),
        close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
        ..Default::default()
    }
    .node(arena);
    StmtExpression {
        expr: Some(call),
        semi_colon_tkn: Some(tokens::char_token(arena, b';')),
        ..Default::default()
    }
    .node(arena)
}

fn new_variable<'a>(arena: &'a Arena, name: &str, leading: tokens::Trivia<'a>) -> Node<'a> {
    let token = tokens::with_trivia(arena, tokens::token(arena, TokenId::T_VARIABLE, name), leading);
    let name = php_parser::ast::Identifier {
        identifier_tkn: Some(token),
        value: token.value,
        ..Default::default()
    }
    .node(arena);
    ExprVariable {
        name: Some(name),
        ..Default::default()
    }
    .node(arena)
}

fn is_assert_call(method_name: &str) -> bool {
    ASSERT_PREFIXES.iter().any(|prefix| method_name.starts_with(prefix))
}

/// The name of a plain variable, `$` included.
fn variable_name<'a>(node: &Node<'a>) -> Option<&'a str> {
    match node {
        Node::ExprVariable(variable) => identifier_name(variable.name.as_ref()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::AddInstanceofAssertForNullableArgument;
    use rustor_base::classsignature::Collector;
    use rustor_base::testing::{assert_rule, with_root};

    /// The rule with a collector that read the source itself.
    fn rule(source: &str) -> AddInstanceofAssertForNullableArgument {
        let mut collector = Collector::new();
        with_root(source, |_, root| collector.collect(root));
        AddInstanceofAssertForNullableArgument::with_collector(Arc::new(collector))
    }

    fn check(source: &str, expected: &str) {
        assert_rule(&rule(source), source, expected);
    }

    #[test]
    fn asserts_a_nullable_argument() {
        check(
            r#"<?php

declare(strict_types=1);

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\ClassMethod\AddInstanceofAssertForNullableArgumentRector\Fixture;

use PHPUnit\Framework\TestCase;
use Rector\PHPUnit\Tests\CodeQuality\Rector\ClassMethod\AddInstanceofAssertForNullableArgumentRector\Source\SomeClassUsedInTests;

final class PassingNullableArg extends TestCase
{
    public function test(): void
    {
        $someObject = $this->getSomeObject();
        $this->process($someObject);
    }

    private function getSomeObject(): ?SomeClassUsedInTests
    {
        if (mt_rand(0, 1)) {
            return new SomeClassUsedInTests();
        }

        return null;
    }

    private function process(SomeClassUsedInTests $someObject): void
    {
        // non nullable required
    }
}"#,
            r#"<?php

declare(strict_types=1);

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\ClassMethod\AddInstanceofAssertForNullableArgumentRector\Fixture;

use PHPUnit\Framework\TestCase;
use Rector\PHPUnit\Tests\CodeQuality\Rector\ClassMethod\AddInstanceofAssertForNullableArgumentRector\Source\SomeClassUsedInTests;

final class PassingNullableArg extends TestCase
{
    public function test(): void
    {
        $someObject = $this->getSomeObject();
        $this->assertInstanceOf(\Rector\PHPUnit\Tests\CodeQuality\Rector\ClassMethod\AddInstanceofAssertForNullableArgumentRector\Source\SomeClassUsedInTests::class, $someObject);
        $this->process($someObject);
    }

    private function getSomeObject(): ?SomeClassUsedInTests
    {
        if (mt_rand(0, 1)) {
            return new SomeClassUsedInTests();
        }

        return null;
    }

    private function process(SomeClassUsedInTests $someObject): void
    {
        // non nullable required
    }
}"#,
        );
    }

    #[test]
    fn skips_an_asserted_variable() {
        let source = r#"<?php

declare(strict_types=1);

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\ClassMethod\AddInstanceofAssertForNullableArgumentRector\Fixture;

use PHPUnit\Framework\TestCase;
use Rector\PHPUnit\Tests\CodeQuality\Rector\ClassMethod\AddInstanceofAssertForNullableArgumentRector\Source\SomeClassUsedInTests;

final class SkipAssertPass extends TestCase
{
    public function test(): void
    {
        $someObject = $this->getSomeObject();
        $this->assertInstanceOf(\stdClass::class, $someObject);
    }

    private function getSomeObject(): ?SomeClassUsedInTests
    {
        if (mt_rand(0, 1)) {
            return new SomeClassUsedInTests();
        }

        return null;
    }
}"#;
        check(source, source);
    }

    #[test]
    fn skips_a_non_nullable_return() {
        let source = r#"<?php

declare(strict_types=1);

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\ClassMethod\AddInstanceofAssertForNullableArgumentRector\Fixture;

use PHPUnit\Framework\TestCase;
use Rector\PHPUnit\Tests\CodeQuality\Rector\ClassMethod\AddInstanceofAssertForNullableArgumentRector\Source\SomeClassUsedInTests;

final class SkipNonNullableType extends TestCase
{
    public function test(): void
    {
        $someObject = $this->getSomeObject();

        $this->process($someObject);
    }

    private function getSomeObject(): SomeClassUsedInTests
    {
        return new SomeClassUsedInTests();
    }

    private function process(SomeClassUsedInTests $someObject)
    {
    }
}"#;
        check(source, source);
    }

    #[test]
    fn skips_a_nullable_parameter() {
        let source = r#"<?php

use PHPUnit\Framework\TestCase;

final class SkipNullableParamTest extends TestCase
{
    public function test(): void
    {
        $someObject = $this->getSomeObject();
        $this->process($someObject);
    }

    private function getSomeObject(): ?SomeClass
    {
        return null;
    }

    private function process(?SomeClass $someObject): void
    {
    }
}"#;
        check(source, source);
    }

    #[test]
    fn asserts_again_after_a_reassignment() {
        check(
            r#"<?php

use PHPUnit\Framework\TestCase;

final class ReassignedTest extends TestCase
{
    public function test(): void
    {
        $someObject = $this->getSomeObject();
        $this->process($someObject);
        $someObject = $this->getSomeObject();
        $this->process($someObject);
    }

    private function getSomeObject(): ?SomeClass
    {
        return null;
    }

    private function process(SomeClass $someObject): void
    {
    }
}"#,
            r#"<?php

use PHPUnit\Framework\TestCase;

final class ReassignedTest extends TestCase
{
    public function test(): void
    {
        $someObject = $this->getSomeObject();
        $this->assertInstanceOf(\SomeClass::class, $someObject);
        $this->process($someObject);
        $someObject = $this->getSomeObject();
        $this->assertInstanceOf(\SomeClass::class, $someObject);
        $this->process($someObject);
    }

    private function getSomeObject(): ?SomeClass
    {
        return null;
    }

    private function process(SomeClass $someObject): void
    {
    }
}"#,
        );
    }

    #[test]
    fn asserts_in_a_test_trait_a_call_on_a_parameter() {
        check(
            r#"<?php

namespace App\Tests;

final class SomeFactory
{
    public function create(): ?SomeClass
    {
        return null;
    }

    public function process(SomeClass $someClass): void
    {
    }
}

trait FactoryAssertTrait
{
    public function assertSomething(SomeFactory $someFactory): void
    {
        $someObject = $someFactory->create();
        $someFactory->process($someObject);
    }
}"#,
            r#"<?php

namespace App\Tests;

final class SomeFactory
{
    public function create(): ?SomeClass
    {
        return null;
    }

    public function process(SomeClass $someClass): void
    {
    }
}

trait FactoryAssertTrait
{
    public function assertSomething(SomeFactory $someFactory): void
    {
        $someObject = $someFactory->create();
        $this->assertInstanceOf(\App\Tests\SomeClass::class, $someObject);
        $someFactory->process($someObject);
    }
}"#,
        );
    }

    #[test]
    fn asserts_inside_a_foreach() {
        check(
            r#"<?php

use PHPUnit\Framework\TestCase;

final class ForeachTest extends TestCase
{
    public function test(): void
    {
        foreach ([1, 2] as $number) {
            $someObject = $this->getSomeObject();
            $this->process($someObject);
        }
    }

    private function getSomeObject(): ?SomeClass
    {
        return null;
    }

    private function process(SomeClass $someObject): void
    {
    }
}"#,
            r#"<?php

use PHPUnit\Framework\TestCase;

final class ForeachTest extends TestCase
{
    public function test(): void
    {
        foreach ([1, 2] as $number) {
            $someObject = $this->getSomeObject();
            $this->assertInstanceOf(\SomeClass::class, $someObject);
            $this->process($someObject);
        }
    }

    private function getSomeObject(): ?SomeClass
    {
        return null;
    }

    private function process(SomeClass $someObject): void
    {
    }
}"#,
        );
    }

    #[test]
    fn removes_the_same_assert_written_later() {
        check(
            r#"<?php

namespace App;

use PHPUnit\Framework\TestCase;

final class RemoveLaterDuplicatedAssert extends TestCase
{
    public function test(): void
    {
        $someObject = $this->getSomeObject();
        $this->process($someObject);
        self::assertInstanceOf(SomeClass::class, $someObject);
    }

    private function getSomeObject(): ?SomeClass
    {
        return null;
    }

    private function process(SomeClass $someObject): void
    {
    }
}"#,
            r#"<?php

namespace App;

use PHPUnit\Framework\TestCase;

final class RemoveLaterDuplicatedAssert extends TestCase
{
    public function test(): void
    {
        $someObject = $this->getSomeObject();
        $this->assertInstanceOf(\App\SomeClass::class, $someObject);
        $this->process($someObject);
    }

    private function getSomeObject(): ?SomeClass
    {
        return null;
    }

    private function process(SomeClass $someObject): void
    {
    }
}"#,
        );
    }

    #[test]
    fn asserts_once_with_the_instance_rule() {
        use crate::add_instanceof_assert_for_nullable_instance::AddInstanceofAssertForNullableInstance;
        use rustor_base::rector::Rector;
        use rustor_base::testing::print;

        let source = r#"<?php

final class CallThenPass extends TestCase
{
    public function test(): void
    {
        $entity = $this->findEntity();
        $this->assertSame('title', $entity->get('title'));
        $this->patchEntity($entity);
    }

    private function findEntity(): ?SomeEntity
    {
        return null;
    }

    private function patchEntity(SomeEntity $someEntity): void
    {
    }
}"#;
        let expected = r#"<?php

final class CallThenPass extends TestCase
{
    public function test(): void
    {
        $entity = $this->findEntity();
        $this->assertInstanceOf(\SomeEntity::class, $entity);
        $this->assertSame('title', $entity->get('title'));
        $this->patchEntity($entity);
    }

    private function findEntity(): ?SomeEntity
    {
        return null;
    }

    private function patchEntity(SomeEntity $someEntity): void
    {
    }
}"#;
        let mut collector = Collector::new();
        with_root(source, |_, root| collector.collect(root));
        let collector = Arc::new(collector);
        let rector = Rector::new(vec![
            Box::new(AddInstanceofAssertForNullableArgument::with_collector(Arc::clone(
                &collector,
            ))),
            Box::new(AddInstanceofAssertForNullableInstance::with_collector(collector)),
        ]);
        let actual = with_root(source, |arena, root| {
            rector.process(arena, root);
            print(root)
        });
        assert_eq!(actual, expected);
    }

    #[test]
    fn keeps_an_argument_asserted_by_a_static_call() {
        let source = r"<?php
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test(): void
    {
        $someObject = $this->find();
        self::assertInstanceOf(Foo::class, $someObject);
        $this->process($someObject);
    }

    private function find(): ?Foo
    {
    }

    private function process(Foo $foo): void
    {
    }
}
";
        check(source, source);
    }
}
