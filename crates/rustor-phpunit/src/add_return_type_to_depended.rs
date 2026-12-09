//! Declares the return type of a test method that returns a value, the one a
//! depending test receives - port of Rector's AddReturnTypeToDependedRector.
//! A public test method with no return type and a single `return` of an
//! expression whose native type its syntax proves - a `new`, a literal, a
//! native function call, a local holding one - gains it.
//!
//! Beyond Rector it declines a method a subclass may redeclare and a returned
//! `true`/`false` literal, whose native type depends on the PHP version.

use std::collections::HashMap;

use php_parser::ast::{Node, StmtClassMethod};
use php_parser::visitor::classresolver::Registry;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classmember::may_be_overridden;
use rustor_base::rule::internal::docblock::{doc_comment, method_leading_token, parse_tag_line};
use rustor_base::rule::internal::methodreturn::{
    add_type, always_returns, collect_returns, contains_yield, expression_type,
};
use rustor_base::rule::internal::nativefunction;
use rustor_base::rule::internal::nativetype::{self, Kind};
use rustor_base::rule::internal::nodeutil::{has_attribute, has_modifier, identifier_name};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::phpunit::extends_test_case;

const TEST_ATTRIBUTE: &str = "PHPUnit\\Framework\\Attributes\\Test";

/// The declarable types a returned scalar expression maps to.
const SCALAR_TYPES: [&str; 5] = ["int", "float", "string", "bool", "array"];

/// Declares the return types.
pub struct AddReturnTypeToDepended;

impl Rule for AddReturnTypeToDepended {
    fn name(&self) -> &'static str {
        "add-return-type-to-depended"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let types = return_types(root);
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
fn return_types(root: &Node<'_>) -> HashMap<usize, String> {
    let mut registry = Registry::new();
    registry.collect_with_resolved_names(root);
    let mut resolver = None;
    let mut types = HashMap::new();
    inspect(root, &mut |node| {
        let Node::StmtClass(class) = node else {
            return true;
        };
        if !extends_test_case(class) {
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
            let resolver = resolver.get_or_insert_with(|| nativetype::Resolver::new(root));
            let Some(type_name) = returned_type(expr, resolver, true) else {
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

/// The native type a returned expression provably has.
fn returned_type(expr: &Node<'_>, resolver: &nativetype::Resolver<'_, '_>, follow_variable: bool) -> Option<String> {
    let scalar = |type_name: &str| SCALAR_TYPES.contains(&type_name).then(|| type_name.to_string());
    match expr {
        Node::ExprNew(new) => {
            let class = new.class.as_ref()?;
            if !matches!(class, Node::Name(_) | Node::NameFullyQualified(_)) {
                return None;
            }
            let resolved = resolved_name(class)?;
            if ["self", "static", "parent"]
                .iter()
                .any(|keyword| resolved.eq_ignore_ascii_case(keyword))
            {
                return None;
            }
            Some(format!("\\{}", resolved.strip_prefix('\\').unwrap_or(resolved)))
        }
        Node::ExprConstFetch(_) => None,
        Node::ExprFunctionCall(_) => nativefunction::return_type(expr).and_then(scalar),
        Node::ExprVariable(_) => {
            if !follow_variable {
                return None;
            }
            if let Some(value) = resolver.value(expr) {
                return returned_type(value, resolver, false);
            }
            match resolver.kind(expr) {
                Kind::Int => Some("int".to_string()),
                Kind::Float => Some("float".to_string()),
                Kind::String => Some("string".to_string()),
                Kind::Array => Some("array".to_string()),
                _ => None,
            }
        }
        _ => expression_type(expr).and_then(scalar),
    }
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
    use super::AddReturnTypeToDepended;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        let expected = if expected.is_empty() { source } else { expected };
        assert_rule(&AddReturnTypeToDepended, source, expected);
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
            r"",
        );
    }
}
