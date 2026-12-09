//! Drops a `$this->items = new ArrayCollection();` statement outside the
//! constructor - port of Rector's RemoveNewArrayCollectionOutsideConstructorRector.
//!
//! Like Rector, it skips test classes and methods whose name contains `remove`
//! or `clear`, where a reset is the point.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Node, StmtClassMethod, StmtTrait};
use php_parser::visitor::nsresolver::attributes_resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classscope::{self, Kind};
use rustor_base::rule::internal::doctrine::{ARRAY_COLLECTION_CLASS, is_name, node_address};
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier_name};
use rustor_base::rule::internal::nodewalk::{inspect_mut, remove_statements};
use rustor_base::rule::internal::phpunit::TestClasses;

const TEST_CASE_CLASS: &str = "PHPUnit\\Framework\\TestCase";

/// Drops the new ArrayCollection() property resets outside the constructor.
#[derive(Default)]
pub struct RemoveNewArrayCollectionOutsideConstructor {
    class_registry: Option<Arc<Registry>>,
}

impl RemoveNewArrayCollectionOutsideConstructor {
    /// Resolves test case parents against project-wide data.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        RemoveNewArrayCollectionOutsideConstructor {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for RemoveNewArrayCollectionOutsideConstructor {
    fn name(&self) -> &'static str {
        "doctrine-remove-new-array-collection-outside-constructor"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut methods = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let test_classes = TestClasses::new(tree, None);
            let is_test_case = |class: &php_parser::ast::StmtClass<'_>| {
                test_classes.is_test_case(class)
                    || self.class_registry.as_deref().is_some_and(|registry| {
                        attributes_resolved_name(&class.attributes)
                            .is_some_and(|name| registry.is_subtype_of(name, TEST_CASE_CLASS))
                    })
            };
            let mut current_trait: Option<&StmtTrait<'a>> = None;
            classscope::walk(tree, &mut |node, scope| {
                match node {
                    Node::StmtTrait(declaration) => current_trait = Some(declaration),
                    Node::StmtClassMethod(method) => {
                        if scope.kind == Kind::Class && scope.class.is_some_and(is_test_case) {
                            return true;
                        }
                        if scope.kind == Kind::Trait && is_test_trait_method(method, current_trait) {
                            return true;
                        }
                        methods.insert(node_address(node));
                    }
                    _ => {}
                }
                true
            });
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if methods.contains(&node_address(node))
                && let Node::StmtClassMethod(method) = node
            {
                changed |= remove_resets(context.arena, method);
            }
            true
        });
        changed
    }
}

/// Drops the top-level `$x->y = new ArrayCollection();` statements of a method
/// that is neither abstract, the constructor, nor a remove/clear method; returns whether it dropped any.
fn remove_resets<'a>(arena: &'a php_parser::ast::Arena, method: &mut StmtClassMethod<'a>) -> bool {
    if has_modifier(method, "abstract") {
        return false;
    }
    let Some(name) = identifier_name(method.name.as_ref()) else {
        return false;
    };
    if name.eq_ignore_ascii_case("__construct") || name.contains("remove") || name.contains("clear") {
        return false;
    }
    let mut removed = false;
    if let Some(Node::StmtStmtList(body)) = method.stmt.as_mut()
        && let Some(statements) = body.stmts.as_mut()
    {
        remove_statements(arena, statements, &mut |statement| {
            let reset = is_empty_collection_reset(statement);
            removed |= reset;
            reset
        });
    }
    removed
}

/// Whether the statement is `$x->y = new ArrayCollection();`.
fn is_empty_collection_reset(statement: &Node<'_>) -> bool {
    let Node::StmtExpression(expression) = statement else {
        return false;
    };
    let Some(Node::ExprAssign(assign)) = expression.expr.as_ref() else {
        return false;
    };
    if !matches!(assign.var, Some(Node::ExprPropertyFetch(_))) {
        return false;
    }
    let Some(Node::ExprNew(new)) = assign.expr.as_ref() else {
        return false;
    };
    new.args.as_ref().is_none_or(|args| args.is_empty()) && is_name(new.class.as_ref(), ARRAY_COLLECTION_CLASS)
}

/// Mirrors Rector's test trait check: a public non-static method of a trait in
/// a Test/Tests namespace, or one named test*.
fn is_test_trait_method(method: &StmtClassMethod<'_>, declaration: Option<&StmtTrait<'_>>) -> bool {
    if has_modifier(method, "private") || has_modifier(method, "protected") || has_modifier(method, "static") {
        return false;
    }
    if let Some(declaration) = declaration {
        let name = attributes_resolved_name(&declaration.attributes).unwrap_or_default();
        let parts: std::vec::Vec<&str> = name.strip_prefix('\\').unwrap_or(name).split('\\').collect();
        if parts[..parts.len() - 1]
            .iter()
            .any(|part| *part == "Test" || *part == "Tests")
        {
            return true;
        }
    }
    identifier_name(method.name.as_ref()).is_some_and(|name| name.starts_with("test"))
}

#[cfg(test)]
mod tests {
    use super::RemoveNewArrayCollectionOutsideConstructor;
    use rustor_base::testing::assert_rule;

    fn assert_unchanged(source: &str) {
        assert_rule(&RemoveNewArrayCollectionOutsideConstructor::default(), source, source);
    }

    #[test]
    fn drops_an_empty_array_collection_reset_outside_the_constructor() {
        assert_rule(
            &RemoveNewArrayCollectionOutsideConstructor::default(),
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
final class SomeClass
{
    public function anotherMethod()
    {
        $this->items = new ArrayCollection();
        $this->run();
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
final class SomeClass
{
    public function anotherMethod()
    {
        $this->run();
    }
}"#,
        );
    }

    #[test]
    fn keeps_the_constructor_assignment() {
        assert_unchanged(
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
final class SomeClass
{
    public function __construct()
    {
        $this->items = new ArrayCollection();
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_reset_with_items() {
        assert_unchanged(
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
final class SomeClass
{
    public function anotherMethod($items)
    {
        $this->items = new ArrayCollection($items);
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_reset_in_a_clear_method() {
        assert_unchanged(
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
final class SomeClass
{
    public function clearItems()
    {
        $this->items = new ArrayCollection();
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_nested_reset() {
        assert_unchanged(
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
final class SomeClass
{
    public function anotherMethod($flag)
    {
        if ($flag) {
            $this->items = new ArrayCollection();
        }
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_reset_in_a_test_case() {
        assert_unchanged(
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function prepare()
    {
        $this->items = new ArrayCollection();
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_reset_in_a_trait_of_a_tests_namespace() {
        assert_unchanged(
            r#"<?php
namespace App\Tests;
use Doctrine\Common\Collections\ArrayCollection;
trait SomeTrait
{
    public function prepare()
    {
        $this->items = new ArrayCollection();
    }
}"#,
        );
    }
}
