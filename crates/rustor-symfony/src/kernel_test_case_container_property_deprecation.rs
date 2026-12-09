//! Replaces the KernelTestCase::$container property Symfony 5.3 deprecated with self::getContainer().

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classscope::Kind;
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodeutil::{identifier_name, move_leading_trivia, name_text};
use rustor_base::rule::internal::nodewalk::replace_with_parent;
use rustor_base::rule::internal::objecttype::{Resolver, walk};
use rustor_base::rule::internal::snippet::parse_expression;

const KERNEL_TEST_CASE_CLASS: &str = "Symfony\\Bundle\\FrameworkBundle\\Test\\KernelTestCase";

/// Turns a `self::$container` read in a KernelTestCase subclass into `self::getContainer()`. Only a read changes -
/// a call result cannot be written to.
#[derive(Default)]
pub struct KernelTestCaseContainerPropertyDeprecation {
    class_registry: Option<Arc<Registry>>,
}

impl KernelTestCaseContainerPropertyDeprecation {
    /// Proves a test case extends KernelTestCase through project classes.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        KernelTestCaseContainerPropertyDeprecation {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for KernelTestCaseContainerPropertyDeprecation {
    fn name(&self) -> &'static str {
        "kernel-test-case-container-property-deprecation"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut fetches: HashSet<usize> = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            walk(tree, &mut |node, scope| {
                let Node::ExprStaticPropertyFetch(fetch) = node else {
                    return;
                };
                if scope.kind != Kind::Class
                    || !fetch.class.as_ref().is_some_and(is_self)
                    || !fetch.prop.as_ref().is_some_and(is_container)
                {
                    return;
                }
                if resolver.is_subtype(&scope.class_name, KERNEL_TEST_CASE_CLASS) {
                    fetches.insert(node_address(node));
                }
            });
        }
        if fetches.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        replace_with_parent(
            root,
            &mut |child, parent| fetches.contains(&node_address(child)) && is_read(child, parent),
            &mut |child| {
                let mut call = parse_expression(arena, "self::getContainer()")?;
                move_leading_trivia(arena, child, &mut call);
                changed = true;
                Some(call)
            },
        );
        changed
    }
}

fn is_self(class: &Node<'_>) -> bool {
    matches!(class, Node::Name(_)) && name_text(class).eq_ignore_ascii_case("self")
}

fn is_container(property: &Node<'_>) -> bool {
    matches!(property, Node::ExprVariable(variable) if identifier_name(variable.name.as_ref()) == Some("$container"))
}

/// Allows the positions that only read the property: an assigned value, a call receiver, a returned value and a
/// by-value argument.
fn is_read(node: &Node<'_>, parent: &Node<'_>) -> bool {
    let address = node_address(node);
    let is = |slot: &Option<Node<'_>>| slot.as_ref().is_some_and(|slot| node_address(slot) == address);
    match parent {
        Node::ExprAssign(typed) => is(&typed.expr),
        Node::ExprMethodCall(typed) => is(&typed.var),
        Node::ExprNullsafeMethodCall(typed) => is(&typed.var),
        Node::StmtReturn(_) => true,
        Node::Argument(typed) => typed.ampersand_tkn.is_none(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::KernelTestCaseContainerPropertyDeprecation;
    use rustor_base::testing::assert_rule;

    #[test]
    fn reads_the_container_through_the_getter() {
        assert_rule(
            &KernelTestCaseContainerPropertyDeprecation::default(),
            r#"<?php
use Symfony\Bundle\FrameworkBundle\Test\KernelTestCase;
class SomeTest extends KernelTestCase
{
    protected function setUp(): void
    {
        $container = self::$container;
    }
}"#,
            r#"<?php
use Symfony\Bundle\FrameworkBundle\Test\KernelTestCase;
class SomeTest extends KernelTestCase
{
    protected function setUp(): void
    {
        $container = self::getContainer();
    }
}"#,
        );
    }

    #[test]
    fn leaves_another_class_another_test_case_and_a_write_untouched() {
        assert_rule(
            &KernelTestCaseContainerPropertyDeprecation::default(),
            r#"<?php
use Symfony\Bundle\FrameworkBundle\Test\KernelTestCase;
use PHPUnit\Framework\TestCase;
class SomeTest extends KernelTestCase
{
    protected function setUp(): void
    {
        $container = \Foo::$container;
        self::$container = null;
    }
}
class OtherTest extends TestCase
{
    protected function setUp(): void
    {
        $container = self::$container;
    }
}"#,
            r#"<?php
use Symfony\Bundle\FrameworkBundle\Test\KernelTestCase;
use PHPUnit\Framework\TestCase;
class SomeTest extends KernelTestCase
{
    protected function setUp(): void
    {
        $container = \Foo::$container;
        self::$container = null;
    }
}
class OtherTest extends TestCase
{
    protected function setUp(): void
    {
        $container = self::$container;
    }
}"#,
        );
    }
}
