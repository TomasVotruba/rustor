//! Drops an `Assert::assertNotNull($collection)` statement - port of Rector's
//! RemoveAssertNotNullOnCollectionRector.
//!
//! Where Rector takes any Collection PHPStan infers, null removed, this needs
//! the value proven never null: a non-nullable native Collection type, or a
//! non-nullable `@var` Collection on a property the constructor assigns on
//! every path.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Node, StmtExpression};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::{CollectionTypes, is_name, node_address};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{remove_statements, rewrite_statements};
use rustor_base::rule::internal::objecttype;

const ASSERT_CLASS: &str = "PHPUnit\\Framework\\Assert";

/// Drops the assertNotNull() calls on Collections.
#[derive(Default)]
pub struct RemoveAssertNotNullOnCollection {
    class_registry: Option<Arc<Registry>>,
}

impl RemoveAssertNotNullOnCollection {
    /// Resolves Collection subtypes against project-wide data.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        RemoveAssertNotNullOnCollection {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for RemoveAssertNotNullOnCollection {
    fn name(&self) -> &'static str {
        "doctrine-remove-assert-not-null-on-collection"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut removed = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let mut collection_types = None;
            objecttype::walk(tree, &mut |node, scope| {
                let Node::StmtExpression(statement) = node else {
                    return;
                };
                let Some(argument) = assert_not_null_argument(statement) else {
                    return;
                };
                let types =
                    collection_types.get_or_insert_with(|| CollectionTypes::new(tree, self.class_registry.as_deref()));
                let value = types.value(argument, scope);
                if value.is_collection && !value.nullable && (value.native || value.initialized) {
                    removed.insert(node_address(node));
                }
            });
        }
        if removed.is_empty() {
            return false;
        }
        rewrite_statements(root, &mut |statements| {
            remove_statements(context.arena, statements, &mut |statement| {
                removed.contains(&node_address(statement))
            });
        });
        true
    }
}

/// The checked value of an `Assert::assertNotNull()` statement.
fn assert_not_null_argument<'t, 'a>(statement: &'t StmtExpression<'a>) -> Option<&'t Node<'a>> {
    let Some(Node::ExprStaticCall(call)) = statement.expr.as_ref() else {
        return None;
    };
    if !is_name(call.class.as_ref(), ASSERT_CLASS)
        || !identifier_name(call.call.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("assertNotNull"))
    {
        return None;
    }
    let Some(Node::Argument(argument)) = call.args.as_deref().unwrap_or_default().first() else {
        return None;
    };
    if argument.name.is_some() || argument.variadic_tkn.is_some() {
        return None;
    }
    argument.expr.as_ref()
}

#[cfg(test)]
mod tests {
    use super::RemoveAssertNotNullOnCollection;
    use rustor_base::testing::assert_rule;

    fn assert_unchanged(source: &str) {
        assert_rule(&RemoveAssertNotNullOnCollection::default(), source, source);
    }

    #[test]
    fn drops_assert_not_null_on_a_native_collection_property() {
        assert_rule(
            &RemoveAssertNotNullOnCollection::default(),
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    public Collection $items;

    public function someMethod()
    {
        \PHPUnit\Framework\Assert::assertNotNull($this->items, 'some message');
        $this->run();
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    public Collection $items;

    public function someMethod()
    {
        $this->run();
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_nullable_collection_alone() {
        assert_unchanged(
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    public ?Collection $items;

    public function someMethod()
    {
        \PHPUnit\Framework\Assert::assertNotNull($this->items);
    }
}"#,
        );
    }

    #[test]
    fn leaves_an_array_alone() {
        assert_unchanged(
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    public array $items;

    public function someMethod()
    {
        \PHPUnit\Framework\Assert::assertNotNull($this->items);
    }
}"#,
        );
    }

    #[test]
    fn leaves_an_untyped_property_without_constructor_assignment_alone() {
        assert_unchanged(
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /** @var Collection */
    public $items;

    public function someMethod()
    {
        \PHPUnit\Framework\Assert::assertNotNull($this->items);
    }
}"#,
        );
    }
}
