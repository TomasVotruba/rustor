//! Declares the return type of a test method that returns a value, the one a
//! depending test receives - port of Rector's AddReturnTypeToDependedRector.
//! A public test method with no return type and a single `return` of an
//! expression whose native type its syntax proves - a `new`, a literal, a
//! native function call, a static call the project declares a return type for,
//! a parameter declared with a class, a local every write assigns one - gains it.
//!
//! Beyond Rector it declines a method a subclass may redeclare and a returned
//! `true`/`false` literal, whose native type depends on the PHP version.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Node, StmtClassMethod};
use php_parser::visitor::classresolver::Registry;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classmember::may_be_overridden;
use rustor_base::rule::internal::docblock::{doc_comment, method_leading_token, parse_tag_line};
use rustor_base::rule::internal::flow::Kind;
use rustor_base::rule::internal::localvalue::{Values, assigned_values};
use rustor_base::rule::internal::methodreturn::{
    add_type, always_returns, collect_returns, contains_yield, expression_type, parameter_class,
};
use rustor_base::rule::internal::nativefunction;
use rustor_base::rule::internal::nodeutil::{has_attribute, has_modifier, identifier_name};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::phpunit::TestClasses;
use rustor_base::rule::internal::types::Types;
use rustor_base::rule::internal::variablescope::has_hidden_access;

const TEST_ATTRIBUTE: &str = "PHPUnit\\Framework\\Attributes\\Test";

/// The declarable types a returned scalar expression maps to.
const SCALAR_TYPES: [&str; 5] = ["int", "float", "string", "bool", "array"];

/// The declared return types a returned static call may take.
const UNDECLARABLE_TYPES: [&str; 5] = ["void", "never", "null", "self", "static"];

/// Declares the return types.
#[derive(Default)]
pub struct AddReturnTypeToDepended {
    signatures: Option<Arc<Collector>>,
    class_registry: Option<Arc<classresolver::Registry>>,
}

impl AddReturnTypeToDepended {
    pub fn new() -> Self {
        Self::default()
    }

    /// Also types a returned static call by the return type the project declares.
    pub fn with_signatures(signatures: Arc<Collector>) -> Self {
        Self {
            signatures: Some(signatures),
            class_registry: None,
        }
    }

    /// Judges test cases by the project-wide class hierarchy.
    pub fn with_class_registry(mut self, class_registry: Arc<classresolver::Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for AddReturnTypeToDepended {
    fn name(&self) -> &'static str {
        "add-return-type-to-depended"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["test"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let types = return_types(root, context, self.signatures.as_deref(), &test_classes);
        if types.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            if let Node::StmtClassMethod(method) = node
                && let Some(type_name) = types.get(&method_id(method))
            {
                add_type(context.arena, method, type_name);
            }
            true
        });
        true
    }
}

fn method_id(method: &StmtClassMethod<'_>) -> usize {
    std::ptr::from_ref(method) as usize
}

/// The type to declare per method, keyed by [`method_id`].
fn return_types<'a>(
    root: &Node<'a>,
    context: &FileContext<'a>,
    signatures: Option<&Collector>,
    test_classes: &TestClasses,
) -> HashMap<usize, String> {
    let mut registry = Registry::new();
    registry.collect_with_resolved_names(root);
    let mut resolver = None;
    let kinds = context.file_object_types(root);
    let mut types = HashMap::new();
    inspect(root, &mut |node| {
        let Node::StmtClass(class) = node else {
            return true;
        };
        if !test_classes.is_test_case(class) {
            return false;
        }
        for statement in class.stmts.iter().flatten() {
            let Node::StmtClassMethod(method) = statement else {
                continue;
            };
            if method.return_type.is_some() || !is_test_method(method) {
                continue;
            }
            let Some(body @ Node::StmtStmtList(_)) = &method.stmt else {
                continue;
            };
            if contains_yield(body) || !always_returns(body) {
                continue;
            }
            let returns = collect_returns(body);
            let [only] = returns.as_slice() else {
                continue;
            };
            let Some(expr) = &only.expr else {
                continue;
            };
            let resolver = resolver.get_or_insert_with(|| Values::new(root, context));
            let returned = Returned {
                method,
                body,
                resolver,
                kinds: &kinds,
                signatures,
            };
            let Some(type_name) = returned.type_of(expr, true) else {
                continue;
            };
            let method_name = identifier_name(method.name.as_ref()).unwrap_or_default();
            if may_be_overridden(class, method_name, Some(&registry)) {
                continue;
            }
            types.insert(method_id(method), type_name);
        }
        false
    });
    types
}

/// What a returned expression is typed with.
struct Returned<'r, 't, 'a> {
    method: &'r StmtClassMethod<'a>,
    body: &'r Node<'a>,
    resolver: &'r Values<'t, 'a>,
    kinds: &'r Types<'t>,
    signatures: Option<&'r Collector>,
}

impl Returned<'_, '_, '_> {
    /// The native type a returned expression provably has.
    fn type_of(&self, expr: &Node<'_>, follow_variable: bool) -> Option<String> {
        let scalar = |type_name: &str| SCALAR_TYPES.contains(&type_name).then(|| type_name.to_string());
        match expr {
            Node::ExprNew(new) => {
                let class = new.class.as_ref()?;
                if !matches!(class, Node::Name(_) | Node::NameFullyQualified(_)) {
                    return None;
                }
                class_type(class)
            }
            Node::ExprStaticCall(call) => self.static_call_type(call.class.as_ref()?, call.call.as_ref()?),
            Node::ExprConstFetch(_) => None,
            Node::ExprFunctionCall(_) => nativefunction::return_type(expr).and_then(scalar),
            Node::ExprVariable(_) => {
                if !follow_variable {
                    return None;
                }
                if let Some(class) = parameter_class(self.method, expr) {
                    return Some(format!("\\{}", class.strip_prefix('\\').unwrap_or(class)));
                }
                if let Some(value) = self.resolver.get(expr) {
                    return self.type_of(value, false);
                }
                match self.kinds.kind(expr) {
                    Kind::Int => Some("int".to_string()),
                    Kind::Float => Some("float".to_string()),
                    Kind::String => Some("string".to_string()),
                    Kind::Array => Some("array".to_string()),
                    _ => self.assigned_type(expr),
                }
            }
            _ => expression_type(expr).and_then(scalar),
        }
    }

    /// The return type the project declares for a static call on a named class.
    fn static_call_type(&self, class: &Node<'_>, name: &Node<'_>) -> Option<String> {
        let signatures = self.signatures?;
        if !matches!(class, Node::Name(_) | Node::NameFullyQualified(_)) {
            return None;
        }
        let class_name = class_type(class)?;
        let method = signatures.declared_method(&class_name, identifier_name(Some(name))?)?;
        let type_name = method.return_type.source.as_str();
        if !method.is_static
            || type_name.is_empty()
            || UNDECLARABLE_TYPES
                .iter()
                .any(|undeclarable| type_name.trim_start_matches('?').eq_ignore_ascii_case(undeclarable))
        {
            return None;
        }
        Some(type_name.to_string())
    }

    /// The one type of a local every write assigns, one of them a statement of
    /// the method body itself, so the local is defined wherever it is returned.
    fn assigned_type(&self, expr: &Node<'_>) -> Option<String> {
        let Node::ExprVariable(variable) = expr else {
            return None;
        };
        let name = identifier_name(variable.name.as_ref()).filter(|name| *name != "$this")?;
        if has_hidden_access(self.body) {
            return None;
        }
        let (values, written) = assigned_values(self.body, name);
        if written || !self.assigns_on_top(name) {
            return None;
        }
        let mut types = values.iter().map(|value| self.type_of(value, false));
        let first = types.next()??;
        types
            .all(|type_name| type_name.as_deref() == Some(first.as_str()))
            .then_some(first)
    }

    /// Whether a statement of the method body itself assigns the local.
    fn assigns_on_top(&self, name: &str) -> bool {
        let Node::StmtStmtList(list) = self.body else {
            return false;
        };
        list.stmts.iter().flatten().any(|statement| {
            matches!(statement, Node::StmtExpression(statement)
                if matches!(statement.expr.as_ref(), Some(Node::ExprAssign(assign))
                    if matches!(assign.var.as_ref(), Some(Node::ExprVariable(variable))
                        if identifier_name(variable.name.as_ref()) == Some(name))))
        })
    }
}

/// The fully qualified type of a named class, not self, static or parent.
fn class_type(class: &Node<'_>) -> Option<String> {
    let resolved = resolved_name(class)?;
    if ["self", "static", "parent"]
        .iter()
        .any(|keyword| resolved.eq_ignore_ascii_case(keyword))
    {
        return None;
    }
    Some(format!("\\{}", resolved.strip_prefix('\\').unwrap_or(resolved)))
}

/// Whether PHPUnit runs the public method as a test: named `test*`, or
/// marked `#[Test]` or `@test`.
fn is_test_method(method: &StmtClassMethod<'_>) -> bool {
    if ["private", "protected", "static"]
        .iter()
        .any(|modifier| has_modifier(method, modifier))
    {
        return false;
    }
    if identifier_name(method.name.as_ref()).is_some_and(|name| name.starts_with("test")) {
        return true;
    }
    if has_attribute(method.attr_groups.as_deref().unwrap_or_default(), TEST_ATTRIBUTE) {
        return true;
    }
    doc_comment(method_leading_token(method)).is_some_and(|(_, comment)| {
        comment
            .lines()
            .any(|line| parse_tag_line(line).is_some_and(|tag| tag.name == "@test"))
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::AddReturnTypeToDepended;
    use rustor_base::classsignature::Collector;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        let expected = if expected.is_empty() { source } else { expected };
        assert_rule(&AddReturnTypeToDepended::new(), source, expected);
    }

    #[test]
    fn types_a_returned_new() {
        check(
            r"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddReturnTypeToDependedRector\Fixture;

use PHPUnit\Framework\TestCase;

final class SomeFileTest extends TestCase
{
    public function test()
    {
        return new \stdClass();
    }
}",
            r"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddReturnTypeToDependedRector\Fixture;

use PHPUnit\Framework\TestCase;

final class SomeFileTest extends TestCase
{
    public function test(): \stdClass
    {
        return new \stdClass();
    }
}",
        );
    }

    #[test]
    fn types_a_returned_local() {
        check(
            r"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddReturnTypeToDependedRector\Fixture;

use PHPUnit\Framework\TestCase;

final class VariableAssigned extends TestCase
{
    public function test()
    {
        $someValue = rand(0, 1);

        return $someValue;
    }
}",
            r"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddReturnTypeToDependedRector\Fixture;

use PHPUnit\Framework\TestCase;

final class VariableAssigned extends TestCase
{
    public function test(): int
    {
        $someValue = rand(0, 1);

        return $someValue;
    }
}",
        );
    }

    #[test]
    fn skips_a_docblock_typed_param() {
        check(
            r"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddReturnTypeToDependedRector\Fixture;

use PHPUnit\Framework\TestCase;

final class SkipDocblockBasedType extends TestCase
{
    /**
     * @param int $someValue
     */
    public function test($someValue)
    {
        return $someValue;
    }
}",
            r"",
        );
    }

    #[test]
    fn skips_non_test_methods() {
        check(
            r"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddReturnTypeToDependedRector\Fixture;

use PHPUnit\Framework\TestCase;

final class SkipNonTestMethods extends TestCase
{
    public function nonTestMethod()
    {
        return new \stdClass();
    }

    private function testNotMethod()
    {
        return new \stdClass();
    }
}",
            r"",
        );
    }

    #[test]
    fn skips_a_silent_void() {
        check(
            r"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddReturnTypeToDependedRector\Fixture;

use PHPUnit\Framework\TestCase;

final class SkipSilentVoid extends TestCase
{
    public function test()
    {
        if (rand(0, 1)) {
            return;
        }

        return new \stdClass();
    }
}",
            r"",
        );
    }

    #[test]
    fn skips_a_returned_bool_literal() {
        check(
            r"<?php

use PHPUnit\Framework\TestCase;

final class SkipBoolTest extends TestCase
{
    public function test()
    {
        return true;
    }
}",
            r"",
        );
    }

    #[test]
    fn skips_a_method_a_subclass_redeclares() {
        check(
            r"<?php

use PHPUnit\Framework\TestCase;

class SkipOpenTest extends TestCase
{
    public function test()
    {
        return new \stdClass();
    }
}

final class ChildTest extends SkipOpenTest
{
    public function test()
    {
        return 1;
    }
}",
            r"<?php

use PHPUnit\Framework\TestCase;

class SkipOpenTest extends TestCase
{
    public function test()
    {
        return new \stdClass();
    }
}

final class ChildTest extends SkipOpenTest
{
    public function test(): int
    {
        return 1;
    }
}",
        );
    }

    #[test]
    fn types_a_returned_class_param() {
        check(
            r"<?php

use PHPUnit\Framework\TestCase;

final class SftpTest extends TestCase
{
    #[\PHPUnit\Framework\Attributes\Depends('testConstructor')]
    public function testPasswordLogin(\App\Sftp $sftp)
    {
        $this->assertTrue($sftp->login('user', 'password'));

        return $sftp;
    }
}",
            r"<?php

use PHPUnit\Framework\TestCase;

final class SftpTest extends TestCase
{
    #[\PHPUnit\Framework\Attributes\Depends('testConstructor')]
    public function testPasswordLogin(\App\Sftp $sftp): \App\Sftp
    {
        $this->assertTrue($sftp->login('user', 'password'));

        return $sftp;
    }
}",
        );
    }

    #[test]
    fn skips_a_reassigned_or_untyped_param() {
        check(
            r"<?php

use PHPUnit\Framework\TestCase;

final class SkipParamTest extends TestCase
{
    public function testReassigned(\App\Sftp $sftp)
    {
        $sftp = make();

        return $sftp;
    }

    public function testUntyped($sftp)
    {
        return $sftp;
    }
}",
            r"",
        );
    }

    #[test]
    fn types_a_returned_local_new_with_calls_on_it() {
        check(
            r"<?php

use PHPUnit\Framework\TestCase;

final class ScpTest extends TestCase
{
    public function testConstructor()
    {
        $scp = new \App\Scp('localhost');
        $this->assertTrue(
            $scp->login('user', 'password')
        );

        return $scp;
    }
}",
            r"<?php

use PHPUnit\Framework\TestCase;

final class ScpTest extends TestCase
{
    public function testConstructor(): \App\Scp
    {
        $scp = new \App\Scp('localhost');
        $this->assertTrue(
            $scp->login('user', 'password')
        );

        return $scp;
    }
}",
        );
    }

    #[test]
    fn skips_a_local_defined_only_in_a_branch() {
        check(
            r"<?php

use PHPUnit\Framework\TestCase;

final class SkipBranchTest extends TestCase
{
    public function test()
    {
        if (rand(0, 1)) {
            $scp = new \App\Scp('localhost');
        }

        return $scp;
    }
}",
            r"",
        );
    }

    fn check_with_signatures(source: &str, expected: &str) {
        let callees = r"<?php
namespace App;
final class Dsa
{
    public static function createParameters(int $length = 2048): Parameters {}
    public static function nothing(): void {}
    public static function same(): static {}
    public function notStatic(): Parameters {}
}";
        let mut signatures = Collector::new();
        for code in [callees, source] {
            rustor_base::testing::with_root(code, |_, root| signatures.collect(root));
        }
        let expected = if expected.is_empty() { source } else { expected };
        assert_rule(
            &AddReturnTypeToDepended::with_signatures(Arc::new(signatures)),
            source,
            expected,
        );
    }

    #[test]
    fn types_a_local_every_write_assigns_a_static_call() {
        check_with_signatures(
            r"<?php

use App\Dsa;
use PHPUnit\Framework\TestCase;

final class CreateKeyTest extends TestCase
{
    public function testCreateParameters()
    {
        $dsa = Dsa::createParameters();
        $this->assertNotEmpty((string) $dsa);

        $dsa = Dsa::createParameters(512);

        return $dsa;
    }

    public function testDirect()
    {
        return Dsa::createParameters();
    }
}",
            r"<?php

use App\Dsa;
use PHPUnit\Framework\TestCase;

final class CreateKeyTest extends TestCase
{
    public function testCreateParameters(): \App\Parameters
    {
        $dsa = Dsa::createParameters();
        $this->assertNotEmpty((string) $dsa);

        $dsa = Dsa::createParameters(512);

        return $dsa;
    }

    public function testDirect(): \App\Parameters
    {
        return Dsa::createParameters();
    }
}",
        );
    }

    #[test]
    fn skips_undeclarable_or_unknown_static_calls() {
        check_with_signatures(
            r"<?php

use App\Dsa;
use PHPUnit\Framework\TestCase;

final class SkipStaticTest extends TestCase
{
    public function testVoid()
    {
        return Dsa::nothing();
    }

    public function testStatic()
    {
        return Dsa::same();
    }

    public function testNotStatic()
    {
        return Dsa::notStatic();
    }

    public function testUnknown()
    {
        return Unknown::createParameters();
    }
}",
            r"",
        );
    }

    #[test]
    fn types_a_local_by_its_last_assignment() {
        check_with_signatures(
            r"<?php

use App\Dsa;
use PHPUnit\Framework\TestCase;

final class ReassignedTest extends TestCase
{
    public function testMixed()
    {
        $dsa = Dsa::createParameters();
        $dsa = new \App\Other();

        return $dsa;
    }
}",
            r"<?php

use App\Dsa;
use PHPUnit\Framework\TestCase;

final class ReassignedTest extends TestCase
{
    public function testMixed(): \App\Other
    {
        $dsa = Dsa::createParameters();
        $dsa = new \App\Other();

        return $dsa;
    }
}",
        );
    }
}
