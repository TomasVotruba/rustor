use std::collections::HashSet;

use php_parser::ast::{Arena, Node, StmtClass, StmtClassMethod};
use php_parser::visitor::classresolver::Registry;
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use crate::rule::internal::callarg;
use crate::rule::internal::classscope::{Kind, Scope};
use crate::rule::internal::nodeutil::identifier_name;
use crate::rule::internal::nodewalk::inspect;

use super::assert_call::{AssertCall, inspect_assert_calls_by};
use super::by_value::by_value_assert_calls_by;
use super::call::read_call;
use super::test_case_call::{
    CallSet, each_test_case_by, each_test_case_mut_by, inspect_scoped_by, inspect_test_classes_by, is_self_reference,
    is_test_case_call, test_case_calls_by,
};
use super::test_method::{each_test_method_by, each_test_method_mut_by};
use super::{TEST_CASE_CLASS, extends_test_case};

/// Answers which classes of one file are PHPUnit test cases: a class whose
/// parent ends in `TestCase`, or one the registry proves extends
/// PHPUnit\Framework\TestCase or a class ending in `TestCase`, e.g. a vendor
/// one, through collected and vendor classes. The registry is
/// asked up front for the classes the file declares and calls statically.
#[derive(Debug, Default)]
pub struct TestClasses {
    test_case_subclasses: HashSet<String>,
}

impl TestClasses {
    /// Builds the lookup for one file. Without a registry the classes declared
    /// in root are the project.
    pub fn new(root: &Node<'_>, class_registry: Option<&Registry<'_, '_>>) -> Self {
        match class_registry {
            Some(registry) => Self::with_registry(root, registry),
            None => {
                let mut registry = Registry::new();
                registry.collect_with_resolved_names(root);
                Self::with_registry(root, &registry)
            }
        }
    }

    /// Like [`TestClasses::new`], with the project-wide class hierarchy answering.
    pub fn with_class_registry(root: &Node<'_>, class_registry: Option<&crate::classresolver::Registry>) -> Self {
        match class_registry {
            Some(registry) => Self::collect(root, &|class_fqn| {
                registry.is_subtype_of(class_fqn, TEST_CASE_CLASS)
                    || registry.ancestor_names(class_fqn).iter().any(|parent| {
                        parent
                            .rsplit('\\')
                            .next()
                            .is_some_and(|name| name.to_ascii_lowercase().ends_with("testcase"))
                    })
            }),
            None => Self::new(root, None),
        }
    }

    fn with_registry(root: &Node<'_>, registry: &Registry<'_, '_>) -> Self {
        Self::collect(root, &|class_fqn| registry.is_subtype_of(class_fqn, TEST_CASE_CLASS))
    }

    fn collect(root: &Node<'_>, is_test_case_subclass: &dyn Fn(&str) -> bool) -> Self {
        let mut test_case_subclasses = HashSet::new();
        let mut check = |class_fqn: &str| {
            if is_test_case_subclass(class_fqn) {
                test_case_subclasses.insert(class_fqn.to_string());
            }
        };
        inspect(root, &mut |node| {
            match node {
                Node::StmtClass(class) => {
                    if let Some(class_fqn) = attributes_resolved_name(&class.attributes) {
                        check(class_fqn);
                    }
                }
                Node::ExprStaticCall(call) => {
                    if let Some(class_fqn) = call.class.as_ref().and_then(resolved_name) {
                        check(class_fqn.strip_prefix('\\').unwrap_or(class_fqn));
                    }
                }
                _ => {}
            }
            true
        });
        TestClasses { test_case_subclasses }
    }

    /// Whether the class is a PHPUnit test case.
    pub fn is_test_case(&self, class: &StmtClass<'_>) -> bool {
        extends_test_case(class)
            || attributes_resolved_name(&class.attributes)
                .is_some_and(|class_fqn| self.test_case_subclasses.contains(class_fqn))
    }

    /// Calls visit for every test case class of the tree, see [`super::each_test_case`].
    pub fn each<'t, 'a>(&self, root: &'t Node<'a>, visit: &mut dyn FnMut(&'t StmtClass<'a>)) {
        each_test_case_by(root, &|class| self.is_test_case(class), visit);
    }

    /// Like [`TestClasses::each`], handing over the `Node::StmtClass` to change.
    pub fn each_mut<'a>(&self, root: &mut Node<'a>, visit: &mut dyn FnMut(&mut Node<'a>)) {
        each_test_case_mut_by(root, &|class| self.is_test_case(class), visit);
    }

    /// Walks the body of every test case class, see [`super::inspect_test_classes`].
    pub fn inspect_bodies<'a>(&self, root: &mut Node<'a>, visit: &mut dyn FnMut(&mut Node<'a>) -> bool) {
        inspect_test_classes_by(root, &|class| self.is_test_case(class), visit);
    }

    /// The test case calls under root, see [`super::test_case_calls`].
    pub fn calls(&self, root: &Node<'_>) -> CallSet {
        test_case_calls_by(root, &|class| self.is_test_case(class))
    }

    /// Walks node telling whether each node sits in a test case, see [`super::inspect_scoped`].
    pub fn inspect_scoped<'a>(
        &self,
        node: &mut Node<'a>,
        in_test_case: bool,
        visit: &mut dyn FnMut(&mut Node<'a>, bool) -> bool,
    ) {
        inspect_scoped_by(node, in_test_case, &|class| self.is_test_case(class), visit);
    }

    /// Calls visit for every assertion call under root, see [`super::inspect_assert_calls`].
    pub fn inspect_assert_calls<'a>(
        &self,
        arena: &'a Arena,
        root: &mut Node<'a>,
        visit: &mut dyn FnMut(&mut AssertCall<'_, 'a>),
    ) {
        inspect_assert_calls_by(arena, root, &|class| self.is_test_case(class), visit);
    }

    /// The by-value assert calls under root, see [`super::by_value_assert_calls`].
    pub fn by_value_assert_calls(&self, root: &Node<'_>) -> CallSet {
        by_value_assert_calls_by(root, &|class| self.is_test_case(class))
    }

    /// Calls visit for every test method, see [`super::each_test_method`].
    pub fn each_test_method<'t, 'a>(&self, root: &'t Node<'a>, visit: &mut dyn FnMut(&'t StmtClassMethod<'a>)) {
        each_test_method_by(root, &|class| self.is_test_case(class), visit);
    }

    /// Like [`TestClasses::each_test_method`], handing over the `Node::StmtClassMethod` to change.
    pub fn each_test_method_mut<'a>(&self, root: &mut Node<'a>, visit: &mut dyn FnMut(&mut Node<'a>)) {
        each_test_method_mut_by(root, &|class| self.is_test_case(class), visit);
    }

    /// Whether a node in scope sits in a test case class body.
    pub fn in_test_case(&self, scope: &Scope<&StmtClass<'_>>) -> bool {
        scope.kind == Kind::Class && scope.class.is_some_and(|class| self.is_test_case(class))
    }

    /// The method name of an [`is_test_case_call`] call, in_test_case telling
    /// whether the node sits in a test case; a static call on a class the
    /// registry proves extends TestCase counts too. A first-class callable or
    /// a computed name does not count.
    pub fn call_name<'a>(&self, node: &Node<'a>, in_test_case: bool) -> Option<&'a str> {
        let (method, arguments) = read_call(node)?;
        if callarg::is_first_class_callable(arguments) {
            return None;
        }
        if !is_test_case_call(node, in_test_case) && !self.is_test_case_subclass_call(node) {
            return None;
        }
        identifier_name(method)
    }

    /// Whether the node is a static call on a class the registry proves
    /// extends TestCase.
    fn is_test_case_subclass_call(&self, node: &Node<'_>) -> bool {
        let Node::ExprStaticCall(call) = node else {
            return false;
        };
        if is_self_reference(call.class.as_ref()) {
            return false;
        }
        call.class.as_ref().and_then(resolved_name).is_some_and(|class_fqn| {
            self.test_case_subclasses
                .contains(class_fqn.strip_prefix('\\').unwrap_or(class_fqn))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::TestClasses;
    use crate::rule::internal::classscope;
    use crate::testing::with_root;

    #[test]
    fn names_test_case_calls() {
        let cases: [(&str, &[&str]); 6] = [
            (
                r"<?php class FooTest extends \PHPUnit\Framework\TestCase { function test() { $this->assertTrue(1); self::assertSame(1, 2); static::assertNull(1); } }",
                &["assertTrue", "assertSame", "assertNull"],
            ),
            (
                r"<?php use PHPUnit\Framework\Assert; class Foo { function run() { Assert::assertTrue(1); } }",
                &["assertTrue"],
            ),
            (
                r"<?php abstract class Base extends \PHPUnit\Framework\TestCase {} class FooTest extends Base { function test() { $this->assertTrue(1); } }",
                &["assertTrue"],
            ),
            (
                r"<?php class FooTest extends \PHPUnit\Framework\TestCase { function test() { $this->callback(function () { $this->assertTrue(1); }); } }",
                &["callback", "assertTrue"],
            ),
            (
                r"<?php class Foo { function run() { $this->assertTrue(1); self::assertTrue(1); } }",
                &[],
            ),
            (
                r"<?php class FooTest extends \PHPUnit\Framework\TestCase { function test() { $other->assertTrue(1); $this->assertTrue(...); $this->$name(); } }",
                &[],
            ),
        ];
        for (source, expected) in cases {
            let names = with_root(source, |_, root| {
                let test_classes = TestClasses::new(root, None);
                let mut names = Vec::new();
                classscope::walk(root, &mut |node, scope| {
                    if let Some(name) = test_classes.call_name(node, test_classes.in_test_case(scope)) {
                        names.push(name.to_string());
                    }
                    true
                });
                names
            });
            assert_eq!(names, expected, "{source}");
        }
    }

    #[test]
    fn recognizes_child_of_vendor_base_without_test_case_name() {
        let mut signatures = crate::classsignature::Collector::new();
        with_root(
            r"<?php
namespace Vendor\Testing;
abstract class Elementor_Test_Base extends \WP_UnitTestCase {}",
            |_, root| signatures.collect(root),
        );
        let source = r"<?php
use Vendor\Testing\Elementor_Test_Base;
class Test_Widgets extends Elementor_Test_Base {}
class Widget extends Base {}";
        let recognized = with_root(source, |_, root| {
            let mut registry = crate::classresolver::Registry::new();
            registry.set_signatures(std::sync::Arc::new(signatures));
            registry.collect(root);
            let test_classes = TestClasses::with_class_registry(root, Some(&registry));
            ["Test_Widgets", "Widget"].map(|class_fqn| test_classes.test_case_subclasses.contains(class_fqn))
        });
        assert_eq!(recognized, [true, false]);
    }

    #[test]
    fn recognizes_grandchild_of_vendor_test_case() {
        let source = r"<?php
namespace App;
use Orchestra\Testbench\TestCase;
class BaseTest extends TestCase {}
class ChildTest extends BaseTest {}
class Service extends Base {}";
        let recognized = with_root(source, |_, root| {
            let mut registry = crate::classresolver::Registry::new();
            registry.collect(root);
            let test_classes = TestClasses::with_class_registry(root, Some(&registry));
            ["App\\ChildTest", "App\\Service"].map(|class_fqn| test_classes.test_case_subclasses.contains(class_fqn))
        });
        assert_eq!(recognized, [true, false]);
    }
}
