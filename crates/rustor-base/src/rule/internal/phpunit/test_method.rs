use php_parser::ast::{Node, StmtClass, StmtClassMethod, StmtTrait};
use php_parser::visitor::nsresolver::attributes_resolved_name;

use crate::rule::internal::docblock::{count_tags, doc_comment, method_leading_token};
use crate::rule::internal::nodeutil::{has_attribute, has_modifier, identifier_name};
use crate::rule::internal::nodewalk::{inspect, inspect_mut};

use super::{TEST_ATTRIBUTE, extends_test_case};

/// Whether a public method is one PHPUnit runs as a test: named `test*`,
/// marked `#[Test]` or tagged `@test`.
pub fn is_test_method(method: &StmtClassMethod<'_>) -> bool {
    if !is_public(method) {
        return false;
    }
    if identifier_name(method.name.as_ref()).is_some_and(|name| name.starts_with("test")) {
        return true;
    }
    if has_attribute(method.attr_groups.as_deref().unwrap_or_default(), TEST_ATTRIBUTE) {
        return true;
    }
    doc_comment(method_leading_token(method)).is_some_and(|(_, comment)| count_tags(comment, "@test") > 0)
}

/// Calls visit for every method of a test case, and for every public
/// non-static method of a test trait: a trait in a `Test` or `Tests`
/// namespace, or a method named `test*` - as Rector's TestsNodeAnalyzer reads
/// a trait, whose using class it cannot see.
pub fn each_test_method<'t, 'a>(root: &'t Node<'a>, visit: &mut dyn FnMut(&'t StmtClassMethod<'a>)) {
    each_test_method_by(root, &|class| extends_test_case(class), visit);
}

/// Like [`each_test_method`], is_test_case telling which classes are test cases.
pub(super) fn each_test_method_by<'t, 'a>(
    root: &'t Node<'a>,
    is_test_case: &dyn Fn(&StmtClass<'_>) -> bool,
    visit: &mut dyn FnMut(&'t StmtClassMethod<'a>),
) {
    inspect(root, &mut |node| {
        let (statements, trait_filter) = match node {
            Node::StmtClass(class) if is_test_case(class) => (class.stmts.as_deref(), None),
            Node::StmtTrait(r#trait) => (r#trait.stmts.as_deref(), Some(in_tests_namespace(r#trait))),
            _ => return true,
        };
        for statement in statements.unwrap_or_default() {
            if let Node::StmtClassMethod(method) = statement
                && trait_filter.is_none_or(|in_tests| is_trait_test_method(method, in_tests))
            {
                visit(method);
            }
        }
        true
    });
}

/// Like [`each_test_method`], handing over the `Node::StmtClassMethod` to change.
pub fn each_test_method_mut<'a>(root: &mut Node<'a>, visit: &mut dyn FnMut(&mut Node<'a>)) {
    each_test_method_mut_by(root, &|class| extends_test_case(class), visit);
}

/// Like [`each_test_method_mut`], is_test_case telling which classes are test cases.
pub(super) fn each_test_method_mut_by<'a>(
    root: &mut Node<'a>,
    is_test_case: &dyn Fn(&StmtClass<'_>) -> bool,
    visit: &mut dyn FnMut(&mut Node<'a>),
) {
    inspect_mut(root, &mut |node| {
        let (statements, trait_filter) = match node {
            Node::StmtClass(class) if is_test_case(class) => (class.stmts.as_deref_mut(), None),
            Node::StmtTrait(r#trait) => {
                let in_tests = in_tests_namespace(r#trait);
                (r#trait.stmts.as_deref_mut(), Some(in_tests))
            }
            _ => return true,
        };
        for statement in statements.unwrap_or_default() {
            let picked = match &*statement {
                Node::StmtClassMethod(method) => {
                    trait_filter.is_none_or(|in_tests| is_trait_test_method(method, in_tests))
                }
                _ => false,
            };
            if picked {
                visit(statement);
            }
        }
        true
    });
}

fn is_trait_test_method(method: &StmtClassMethod<'_>, in_tests_namespace: bool) -> bool {
    if !is_public(method) || has_modifier(method, "static") {
        return false;
    }
    in_tests_namespace || identifier_name(method.name.as_ref()).is_some_and(|name| name.starts_with("test"))
}

fn is_public(method: &StmtClassMethod<'_>) -> bool {
    !has_modifier(method, "private") && !has_modifier(method, "protected")
}

fn in_tests_namespace(r#trait: &StmtTrait<'_>) -> bool {
    let fully_qualified = attributes_resolved_name(&r#trait.attributes).unwrap_or_default();
    let parts: std::vec::Vec<&str> = fully_qualified.split('\\').collect();
    parts[..parts.len() - 1]
        .iter()
        .any(|part| *part == "Test" || *part == "Tests")
}

#[cfg(test)]
mod tests {
    use php_parser::ast::Node;

    use super::{each_test_method, is_test_method};
    use crate::rule::internal::nodeutil::identifier_name;
    use crate::testing::with_root;

    #[test]
    fn recognizes_test_methods() {
        let cases = [
            ("public function testFoo() {}", true),
            ("function testFoo() {}", true),
            ("/** @test */ public function foo() {}", true),
            ("/**\n * @test\n */\npublic function foo() {}", true),
            ("/**\n * @testWith [1]\n */\npublic function foo() {}", false),
            ("#[Test] public function foo() {}", true),
            ("#[Other] public function foo() {}", false),
            ("private function testFoo() {}", false),
            ("public function foo() {}", false),
        ];
        for (method, expected) in cases {
            let source =
                format!(r"<?php use PHPUnit\Framework\Attributes\Test; class FooTest extends TestCase {{ {method} }}");
            let is_test = with_root(&source, |_, root| {
                let Node::Root(file) = root else { panic!("root") };
                let Some(Node::StmtClass(class)) = file.stmts.as_deref().unwrap_or_default().get(1) else {
                    panic!("class");
                };
                let Some(Node::StmtClassMethod(method)) = class.stmts.as_deref().unwrap_or_default().first() else {
                    panic!("method");
                };
                is_test_method(method)
            });
            assert_eq!(is_test, expected, "{method}");
        }
    }

    #[test]
    fn visits_methods_of_test_cases_and_test_traits() {
        let source = r"<?php
namespace App\Tests;
trait Helpers { public function check() {} public static function make() {} private function hidden() {} }
class FooTest extends TestCase { private function helper() {} }
class Service { public function testNothing() {} }";
        let names = with_root(source, |_, root| {
            let mut names = Vec::new();
            each_test_method(root, &mut |method| {
                names.push(identifier_name(method.name.as_ref()).unwrap_or_default().to_string());
            });
            names
        });
        assert_eq!(names, ["check", "helper"]);
    }
}
