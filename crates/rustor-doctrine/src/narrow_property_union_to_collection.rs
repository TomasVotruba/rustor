//! Narrows a property type mixing a Doctrine Collection with arrays,
//! ArrayCollection or iterable to Collection: the `@var` tag always, null
//! dropped from it when the property is natively typed Collection, and a native
//! `Collection|array|null` union - its default dropped - when the property is
//! private and its class never writes it an array or null.

use php_parser::ast::{Node, StmtClass, StmtPropertyList};
use php_parser::visitor::leading::leading_token_mut;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docclass;
use rustor_base::rule::internal::doctrine::{
    COLLECTION_CLASS, can_type_as_collection, narrow_collection_union, remove_default, rewrite_doc_tags,
    set_collection_type,
};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::propertyinit::has_modifier;

/// Narrows Collection union property types.
pub struct NarrowPropertyUnionToCollection;

impl Rule for NarrowPropertyUnionToCollection {
    fn name(&self) -> &'static str {
        "doctrine-narrow-property-union-to-collection"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let imports = docclass::collect(root);
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            let retyped = retyped_lists(class);
            for (index, statement) in class.stmts.iter_mut().flatten().enumerate() {
                let native_collection = match statement {
                    Node::StmtPropertyList(list) if !has_modifier(list.modifiers.as_deref(), "abstract") => {
                        is_collection_name(list.r#type.as_ref())
                    }
                    _ => continue,
                };
                if let Some(carrier) = leading_token_mut(statement) {
                    changed |= rewrite_doc_tags(arena, carrier, &mut |tag| {
                        tag.name == "@var" && tag.first && narrow_collection_union(tag, native_collection, &imports)
                    });
                }
                if let Node::StmtPropertyList(list) = statement
                    && retyped.contains(&index)
                {
                    remove_default(list);
                    set_collection_type(arena, list);
                    changed = true;
                }
            }
            true
        });
        changed
    }
}

/// The statement indexes of the property lists whose native union with
/// Collection narrows to Collection.
fn retyped_lists(class: &StmtClass<'_>) -> Vec<usize> {
    class
        .stmts
        .iter()
        .flatten()
        .enumerate()
        .filter_map(|(index, statement)| match statement {
            Node::StmtPropertyList(list) if narrows_native_union(class, list) => Some(index),
            _ => None,
        })
        .collect()
}

fn narrows_native_union(class: &StmtClass<'_>, list: &StmtPropertyList<'_>) -> bool {
    if has_modifier(list.modifiers.as_deref(), "abstract") {
        return false;
    }
    let Some(Node::Union(union)) = &list.r#type else {
        return false;
    };
    union
        .types
        .iter()
        .flatten()
        .any(|member| is_collection_name(Some(member)))
        && can_type_as_collection(class, list)
}

fn is_collection_name(type_node: Option<&Node<'_>>) -> bool {
    match type_node {
        Some(name @ (Node::Name(_) | Node::NameFullyQualified(_))) => resolved_name(name)
            .unwrap_or_default()
            .trim_start_matches('\\')
            .eq_ignore_ascii_case(COLLECTION_CLASS),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::NarrowPropertyUnionToCollection;
    use rustor_base::testing::assert_rule;

    #[test]
    fn narrows_arraycollection_in_a_docblock() {
        assert_rule(
            &NarrowPropertyUnionToCollection,
            r#"<?php
namespace App;

use Doctrine\Common\Collections\ArrayCollection;

final class SomePropertyWithManyTypes
{
    /**
     * @var ArrayCollection<int>|null
     */
    public $items;
}
"#,
            r#"<?php
namespace App;

use Doctrine\Common\Collections\ArrayCollection;

final class SomePropertyWithManyTypes
{
    /**
     * @var \Doctrine\Common\Collections\Collection<int>|null
     */
    public $items;
}
"#,
        );
    }

    #[test]
    fn drops_null_next_to_a_native_collection() {
        assert_rule(
            &NarrowPropertyUnionToCollection,
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class CollectionWithNullType
{
    /**
     * @var Collection<int>|null
     */
    public Collection $items;
}
"#,
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class CollectionWithNullType
{
    /**
     * @var Collection<int>
     */
    public Collection $items;
}
"#,
        );
    }

    #[test]
    fn folds_an_array_into_the_collection_generic() {
        assert_rule(
            &NarrowPropertyUnionToCollection,
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class SomePropertyWithManyTypes
{
    /**
     * @var Collection|int[]
     */
    public $items;

    /**
     * @var (Collection & iterable<Item>)
     */
    public $others;
}
"#,
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class SomePropertyWithManyTypes
{
    /**
     * @var \Doctrine\Common\Collections\Collection<int, int>
     */
    public $items;

    /**
     * @var \Doctrine\Common\Collections\Collection<Item>
     */
    public $others;
}
"#,
        );
    }

    #[test]
    fn narrows_a_native_union_of_a_private_property() {
        assert_rule(
            &NarrowPropertyUnionToCollection,
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class UnionNativeType
{
    private Collection|array|null $keyValues = null;
}
"#,
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class UnionNativeType
{
    private \Doctrine\Common\Collections\Collection $keyValues;
}
"#,
        );
    }

    #[test]
    fn keeps_a_native_union_of_a_public_property_or_one_assigned_an_array() {
        assert_rule(
            &NarrowPropertyUnionToCollection,
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class SkipNativeUnion
{
    public Collection|array|null $items = null;

    private Collection|array $values;

    public function reset()
    {
        $this->values = [];
    }
}
"#,
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class SkipNativeUnion
{
    public Collection|array|null $items = null;

    private Collection|array $values;

    public function reset()
    {
        $this->values = [];
    }
}
"#,
        );
    }
}
