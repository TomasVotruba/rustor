//! Adds `->toArray()` to a Collection passed to array_map() or array_filter(). The array is the second argument of
//! array_map() and the first of array_filter(). Where Rector takes any Collection PHPStan infers, the Collection
//! must be declared natively, or by the `@var` tag of a property with no default that the class writes nothing but
//! Collections to.

use std::sync::Arc;

use php_parser::ast::{Argument, ExprVariable, IntoNode, Node};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::{CollectionTypes, new_method_call};
use rustor_base::rule::internal::funccall::single_name_part;
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::scope::walk;

/// The position of the array each function takes.
const ARRAY_ARGUMENT: [(&str, usize); 2] = [("array_map", 1), ("array_filter", 0)];

/// Turns the Collection arguments into arrays.
#[derive(Default)]
pub struct ArrayMapOnCollectionToArray {
    class_registry: Option<Arc<Registry>>,
}

impl ArrayMapOnCollectionToArray {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves Collection subtypes against project-wide data.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        ArrayMapOnCollectionToArray {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for ArrayMapOnCollectionToArray {
    fn name(&self) -> &'static str {
        "doctrine-array-map-on-collection-to-array"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut arguments = Vec::new();
        {
            let root: &Node<'a> = root;
            let mut collection_types = None;
            walk(root, &mut |node, scope| {
                let Some(argument) = collection_argument(node) else {
                    return;
                };
                let Some(expr @ (Node::ExprVariable(_) | Node::ExprPropertyFetch(_))) = argument.expr.as_ref() else {
                    return;
                };
                let collection_types = collection_types
                    .get_or_insert_with(|| CollectionTypes::new(context, root, self.class_registry.as_deref()));
                let value = collection_types.value(expr, scope);
                // a null or uninitialized value fails array_map() and toArray() alike
                if value.is_collection && (value.native || value.initialized || value.collection_writes) {
                    arguments.push(argument as *const Argument<'_> as usize);
                }
            });
        }
        if arguments.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            if let Node::Argument(argument) = node
                && arguments.contains(&(&**argument as *const Argument<'_> as usize))
                && let Some(expr) = argument.expr.as_mut()
            {
                let collection = std::mem::replace(expr, ExprVariable::default().node(arena));
                *expr = new_method_call(arena, collection, "toArray", None, None);
            }
            true
        });
        true
    }
}

/// The array argument of an array_map() or array_filter() call.
fn collection_argument<'t, 'a>(node: &'t Node<'a>) -> Option<&'t Argument<'a>> {
    let Node::ExprFunctionCall(call) = node else {
        return None;
    };
    let name = text(single_name_part(call.function.as_ref())?.value).to_lowercase();
    let (_, position) = ARRAY_ARGUMENT.iter().find(|(function, _)| *function == name)?;
    let arguments = call.args.as_deref().unwrap_or_default();
    if arguments.len() <= *position {
        return None;
    }
    let leading = arguments[..=*position].iter().all(|argument| {
        matches!(argument, Node::Argument(argument)
            if argument.name.is_none()
                && argument.variadic_tkn.is_none()
                && argument.placeholder_tkn.is_none()
                && argument.expr.is_some())
    });
    match &arguments[*position] {
        Node::Argument(argument) if leading => Some(argument),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::ArrayMapOnCollectionToArray;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&ArrayMapOnCollectionToArray::new(), source, expected);
    }

    #[test]
    fn converts_the_array_map_collection_argument() {
        check(
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    public Collection $items;

    public function merge()
    {
        return array_map(fn ($item) => $item, $this->items);
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    public Collection $items;

    public function merge()
    {
        return array_map(fn ($item) => $item, $this->items->toArray());
    }
}"#,
        );
    }

    #[test]
    fn converts_the_array_filter_collection_argument_of_a_local() {
        check(
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    public Collection $items;

    public function merge()
    {
        $items = $this->items;
        return array_filter($items, fn ($item) => $item);
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    public Collection $items;

    public function merge()
    {
        $items = $this->items;
        return array_filter($items->toArray(), fn ($item) => $item);
    }
}"#,
        );
    }

    #[test]
    fn converts_a_typed_parameter() {
        check(
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    public Collection $items;

    public function merge(Collection $items)
    {
        return array_filter($items);
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    public Collection $items;

    public function merge(Collection $items)
    {
        return array_filter($items->toArray());
    }
}"#,
        );
    }

    #[test]
    fn leaves_an_array_alone() {
        check(
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    public array $items;

    public function merge()
    {
        return array_filter($this->items);
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    public array $items;

    public function merge()
    {
        return array_filter($this->items);
    }
}"#,
        );
    }

    #[test]
    fn converts_a_property_its_docblock_types_that_only_collections_are_written_to() {
        check(
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /** @var Collection<int, string> */
    public $items;

    public function merge()
    {
        return array_filter($this->items);
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /** @var Collection<int, string> */
    public $items;

    public function merge()
    {
        return array_filter($this->items->toArray());
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_docblock_typed_property_with_an_array_default_alone() {
        check(
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /** @var Collection<int, string> */
    public $items = [];

    public function merge()
    {
        return array_filter($this->items);
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /** @var Collection<int, string> */
    public $items = [];

    public function merge()
    {
        return array_filter($this->items);
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_docblock_typed_property_an_array_is_written_to_alone() {
        check(
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /** @var Collection<int, string> */
    public $items;

    public function reset()
    {
        $this->items = [];
    }

    public function merge()
    {
        return array_filter($this->items);
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /** @var Collection<int, string> */
    public $items;

    public function reset()
    {
        $this->items = [];
    }

    public function merge()
    {
        return array_filter($this->items);
    }
}"#,
        );
    }
}
