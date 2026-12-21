//! Asserts a nullable object before it is passed where null is refused - port of
//! Rector's AddInstanceofAssertForNullableArgumentRector. In a test case method
//! (or foreach) body made of expression statements, `$x = $this->find();` with
//! `find(): ?Foo`, followed by `$this->process($x)` with `process(Foo $x)`,
//! gains `$this->assertInstanceOf(\Foo::class, $x);` before the call.
//!
//! Without type inference it reads only `$this` calls to methods the class
//! declares, and declines a variable written or exposed other than its single
//! assignment, a called method a subclass may redeclare, and a trait body.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{
    Arena, Argument, ExprClassConstFetch, ExprMethodCall, ExprVariable, IntoNode, Node, StmtClass, StmtClassMethod,
    StmtExpression, Vec,
};
use php_parser::token::TokenId;
use php_parser::visitor::classresolver::Registry;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::is_first_class_callable;
use rustor_base::rule::internal::classmember::may_be_overridden;
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, has_modifier, identifier, identifier_name};
use rustor_base::rule::internal::nodewalk::{indentation, inspect, inspect_mut};
use rustor_base::rule::internal::phpunit::{AddedAsserts, extends_test_case};
use rustor_base::rule::internal::tokens;
use rustor_base::rule::internal::variablescope::has_hidden_access;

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
pub struct AddInstanceofAssertForNullableArgument;

impl Rule for AddInstanceofAssertForNullableArgument {
    fn name(&self) -> &'static str {
        "add-instanceof-assert-for-nullable-argument"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["testcase"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let classes = class_methods(root);
        if classes.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            let Some(methods) = classes.get(&(&**class as *const StmtClass<'_> as usize)) else {
                return false;
            };
            for statement in class.stmts.iter_mut().flatten() {
                if let Node::StmtClassMethod(method) = statement {
                    changed |= refactor_method(arena, method, methods);
                }
            }
            false
        });
        changed
    }
}

/// What the rule reads of a method the test case declares.
struct MethodInfo {
    /// Foo of a `?Foo` or `Foo|null` return type.
    nullable_return: Option<String>,
    /// Whether each parameter takes a single non-nullable class.
    refuses_null: std::vec::Vec<bool>,
    may_be_redeclared: bool,
}

/// The methods of every test case, by lowercased name, keyed by the class's address.
fn class_methods(root: &Node<'_>) -> HashMap<usize, HashMap<String, MethodInfo>> {
    let mut registry = Registry::new();
    registry.collect_with_resolved_names(root);
    let mut classes = HashMap::new();
    inspect(root, &mut |node| {
        let Node::StmtClass(class) = node else {
            return true;
        };
        if !extends_test_case(class) {
            return false;
        }
        let mut methods = HashMap::new();
        for statement in class.stmts.iter().flatten() {
            let Node::StmtClassMethod(method) = statement else {
                continue;
            };
            let Some(name) = identifier_name(method.name.as_ref()) else {
                continue;
            };
            let info = MethodInfo {
                nullable_return: method.return_type.as_ref().and_then(nullable_class),
                refuses_null: method.params.iter().flatten().map(refuses_null).collect(),
                may_be_redeclared: !has_modifier(method, "private") && may_be_overridden(class, name, Some(&registry)),
            };
            methods.insert(name.to_lowercase(), info);
        }
        classes.insert(&**class as *const StmtClass<'_> as usize, methods);
        false
    });
    classes
}

/// Whether it changed the method.
fn refactor_method<'a>(
    arena: &'a Arena,
    method: &mut StmtClassMethod<'a>,
    methods: &HashMap<String, MethodInfo>,
) -> bool {
    if identifier_name(method.name.as_ref()).is_none() {
        return false;
    }
    let plain_variables = singly_assigned_variables(method);
    let Some(body @ Node::StmtStmtList(_)) = &mut method.stmt else {
        return false;
    };
    if has_hidden_access(body) {
        return false;
    }
    let mut changed = false;
    if let Node::StmtStmtList(list) = body
        && let Some(statements) = &mut list.stmts
    {
        changed |= refactor_statements(arena, statements, &plain_variables, methods);
    }
    inspect_mut(body, &mut |inner| match inner {
        Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtClass(_) => false,
        Node::StmtForeach(foreach) => {
            if let Some(Node::StmtStmtList(list)) = &mut foreach.stmt
                && let Some(statements) = &mut list.stmts
            {
                changed |= refactor_statements(arena, statements, &plain_variables, methods);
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
fn refactor_statements<'a>(
    arena: &'a Arena,
    statements: &mut Vec<'a, Node<'a>>,
    plain_variables: &HashSet<String>,
    methods: &HashMap<String, MethodInfo>,
) -> bool {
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
        if let Some(Node::ExprAssign(assign)) = &expression.expr
            && let Some(name) = assign.var.as_ref().and_then(variable_name)
            && plain_variables.contains(name)
            && let Some(class_name) = assign
                .expr
                .as_ref()
                .and_then(|expr| nullable_return_class(expr, methods))
        {
            nullable.insert(name.to_string(), class_name.to_string());
        }
        if let Some(name) = asserted_variable(expression) {
            nullable.remove(name);
            result.push(statement);
            continue;
        }
        if let Some(name) = match_nullable_argument(&statement, &nullable, methods)
            && let Some(class_name) = nullable.remove(&name)
        {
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

/// The first call in the statement passing a tracked nullable local where its
/// method refuses null.
fn match_nullable_argument(
    statement: &Node<'_>,
    nullable: &HashMap<String, String>,
    methods: &HashMap<String, MethodInfo>,
) -> Option<String> {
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
        let Some(method_name) = identifier_name(call.method.as_ref()) else {
            return true;
        };
        if is_assert_call(method_name) || call.var.as_ref().and_then(variable_name) != Some("$this") {
            return true;
        }
        let Some(method) = methods.get(&method_name.to_lowercase()) else {
            return true;
        };
        if method.may_be_redeclared {
            return true;
        }
        for (position, argument) in arguments.iter().enumerate() {
            let Node::Argument(argument) = argument else {
                return true;
            };
            if argument.name.is_some() || argument.variadic_tkn.is_some() {
                return true;
            }
            let Some(name) = argument.expr.as_ref().and_then(variable_name) else {
                continue;
            };
            if nullable.contains_key(name) && method.refuses_null.get(position) == Some(&true) {
                matched = Some(name.to_string());
                return false;
            }
            return true;
        }
        true
    });
    matched
}

/// Whether a parameter takes a single non-nullable class.
fn refuses_null(param: &Node<'_>) -> bool {
    let Node::Parameter(param) = param else {
        return false;
    };
    param.variadic_tkn.is_none()
        && param.default_value.is_none()
        && param.r#type.as_ref().and_then(class_name).is_some()
}

/// Foo from a `$this->method()` call declaring `?Foo` or `Foo|null`.
fn nullable_return_class<'m>(expr: &Node<'_>, methods: &'m HashMap<String, MethodInfo>) -> Option<&'m str> {
    let Node::ExprMethodCall(call) = expr else {
        return None;
    };
    if call.var.as_ref().and_then(variable_name) != Some("$this")
        || is_first_class_callable(call.args.as_deref().unwrap_or_default())
    {
        return None;
    }
    let method_name = identifier_name(call.method.as_ref())?;
    methods.get(&method_name.to_lowercase())?.nullable_return.as_deref()
}

/// Foo of a `?Foo` or `Foo|null` type.
fn nullable_class(return_type: &Node<'_>) -> Option<String> {
    match return_type {
        Node::Nullable(nullable) => class_name(nullable.expr.as_ref()?),
        Node::Union(union) => {
            let types = union.types.as_deref()?;
            if types.len() != 2 {
                return None;
            }
            let index = types.iter().position(|member| {
                identifier_name(Some(member)).is_some_and(|name| name.eq_ignore_ascii_case("null"))
            })?;
            class_name(&types[1 - index])
        }
        _ => None,
    }
}

/// Resolves a class type node, declining self, static and parent.
fn class_name(type_node: &Node<'_>) -> Option<String> {
    if !matches!(type_node, Node::Name(_) | Node::NameFullyQualified(_)) {
        return None;
    }
    let resolved = resolved_name(type_node)?;
    if ["self", "static", "parent"]
        .iter()
        .any(|keyword| resolved.eq_ignore_ascii_case(keyword))
    {
        return None;
    }
    Some(resolved.strip_prefix('\\').unwrap_or(resolved).to_string())
}

/// The locals of a method assigned exactly once and otherwise only read as an
/// argument, a call target or a fetched object.
fn singly_assigned_variables(method: &StmtClassMethod<'_>) -> HashSet<String> {
    let mut assignments: HashMap<&str, usize> = HashMap::new();
    let mut safe: HashSet<usize> = HashSet::new();
    let key = |variable: &ExprVariable<'_>| variable as *const ExprVariable<'_> as usize;
    let Some(body) = &method.stmt else {
        return HashSet::new();
    };
    inspect(body, &mut |node| {
        match node {
            Node::ExprAssign(assign) => {
                if let Some(Node::ExprVariable(variable)) = &assign.var {
                    *assignments.entry(own_name(variable)).or_default() += 1;
                    safe.insert(key(variable));
                }
            }
            Node::ExprMethodCall(call) => {
                if let Some(Node::ExprVariable(variable)) = &call.var {
                    safe.insert(key(variable));
                }
            }
            Node::ExprPropertyFetch(fetch) => {
                if let Some(Node::ExprVariable(variable)) = &fetch.var {
                    safe.insert(key(variable));
                }
            }
            Node::Argument(argument) => {
                if let Some(Node::ExprVariable(variable)) = &argument.expr
                    && argument.variadic_tkn.is_none()
                {
                    safe.insert(key(variable));
                }
            }
            _ => {}
        }
        true
    });
    let mut unsafe_names: HashSet<&str> = HashSet::new();
    for param in method.params.iter().flatten() {
        if let Node::Parameter(parameter) = param {
            unsafe_names.insert(parameter.var.as_ref().and_then(variable_name).unwrap_or_default());
        }
    }
    inspect(body, &mut |node| {
        if let Node::ExprVariable(variable) = node
            && !safe.contains(&key(variable))
        {
            unsafe_names.insert(own_name(variable));
        }
        true
    });
    assignments
        .into_iter()
        .filter(|(name, count)| *count == 1 && !unsafe_names.contains(name))
        .map(|(name, _)| name.to_string())
        .collect()
}

/// $x from a `->assertInstanceOf(Foo::class, $x)` statement.
fn asserted_variable<'a>(expression: &StmtExpression<'a>) -> Option<&'a str> {
    let Some(Node::ExprMethodCall(call)) = &expression.expr else {
        return None;
    };
    let arguments = call.args.as_deref().unwrap_or_default();
    if arguments.len() < 2
        || !identifier_name(call.method.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("assertInstanceOf"))
    {
        return None;
    }
    let Node::Argument(argument) = &arguments[1] else {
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

/// Like [`variable_name`], empty for a variable-variable.
fn own_name<'a>(variable: &ExprVariable<'a>) -> &'a str {
    identifier_name(variable.name.as_ref()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::AddInstanceofAssertForNullableArgument;
    use rustor_base::testing::assert_rule;

    #[test]
    fn asserts_a_nullable_argument() {
        assert_rule(
            &AddInstanceofAssertForNullableArgument,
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
        assert_rule(&AddInstanceofAssertForNullableArgument, source, source);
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
        assert_rule(&AddInstanceofAssertForNullableArgument, source, source);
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
        assert_rule(&AddInstanceofAssertForNullableArgument, source, source);
    }

    #[test]
    fn skips_a_reassigned_variable() {
        let source = r#"<?php

use PHPUnit\Framework\TestCase;

final class SkipReassignedTest extends TestCase
{
    public function test(): void
    {
        $someObject = $this->getSomeObject();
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
}"#;
        assert_rule(&AddInstanceofAssertForNullableArgument, source, source);
    }

    #[test]
    fn asserts_inside_a_foreach() {
        assert_rule(
            &AddInstanceofAssertForNullableArgument,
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
        assert_rule(
            &AddInstanceofAssertForNullableArgument,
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
        use rustor_base::testing::{print, with_root};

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
        $this->assertSame('title', $entity->get('title'));
        $this->assertInstanceOf(\SomeEntity::class, $entity);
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
        let rector = Rector::new(vec![
            Box::new(AddInstanceofAssertForNullableInstance::new()),
            Box::new(AddInstanceofAssertForNullableArgument),
        ]);
        let actual = with_root(source, |arena, root| {
            rector.process(arena, root);
            print(root)
        });
        assert_eq!(actual, expected);
    }
}
