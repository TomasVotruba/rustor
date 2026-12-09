//! Narrows a `@param` union of a Collection with an array, iterable or
//! ArrayCollection to a generic Collection - port of Rector's
//! NarrowParamUnionToCollectionRector. When the parameter is typed Collection
//! natively, null and a nullable wrapper go too.
//!
//! Beyond Rector a docblock class name must resolve to Doctrine's Collection or
//! ArrayCollection.

use std::collections::HashMap;

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::method_leading_token_mut;
use rustor_base::rule::internal::docclass;
use rustor_base::rule::internal::doctrine::{
    COLLECTION_CLASS, each_method_mut, is_name, narrow_collection_union, rewrite_doc_tags,
};
use rustor_base::rule::internal::nodeutil::text;

/// Narrows the `@param` unions.
pub struct NarrowParamUnionToCollection;

impl Rule for NarrowParamUnionToCollection {
    fn name(&self) -> &'static str {
        "doctrine-narrow-param-union-to-collection"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let imports = docclass::collect(root);
        let mut changed = false;
        each_method_mut(root, &mut |method| {
            let mut native_collections = HashMap::new();
            for parameter in method.params.iter().flatten() {
                if let Node::Parameter(parameter) = parameter
                    && let Some(Node::ExprVariable(variable)) = &parameter.var
                    && let Some(Node::Identifier(identifier)) = &variable.name
                {
                    native_collections.insert(
                        text(identifier.value).to_string(),
                        is_name(parameter.r#type.as_ref(), COLLECTION_CLASS),
                    );
                }
            }
            let Some(carrier) = method_leading_token_mut(method) else {
                return;
            };
            changed |= rewrite_doc_tags(context.arena, carrier, &mut |tag| {
                let native_collection = native_collections.get(&tag.variable).copied().unwrap_or(false);
                tag.name == "@param" && narrow_collection_union(tag, native_collection, &imports)
            });
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::NarrowParamUnionToCollection;
    use rustor_base::testing::assert_rule;

    #[test]
    fn narrows_arraycollection_and_an_array_of_strings() {
        assert_rule(
            &NarrowParamUnionToCollection,
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
final class SomeClass
{
    /**
     * @param ArrayCollection|string[] $items
     */
    public function someMethod($items)
    {
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
final class SomeClass
{
    /**
     * @param \Doctrine\Common\Collections\Collection<int, string> $items
     */
    public function someMethod($items)
    {
    }
}"#,
        );
    }

    #[test]
    fn keeps_the_key_of_a_generic_array() {
        assert_rule(
            &NarrowParamUnionToCollection,
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
final class SomeClass
{
    /**
     * @param ArrayCollection|array<float, string> $items
     */
    public function someMethod($items)
    {
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
final class SomeClass
{
    /**
     * @param \Doctrine\Common\Collections\Collection<float, string> $items
     */
    public function someMethod($items)
    {
    }
}"#,
        );
    }

    #[test]
    fn narrows_arraycollection_next_to_null() {
        assert_rule(
            &NarrowParamUnionToCollection,
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
final class SomeClass
{
    /**
     * @param ArrayCollection|null $items
     */
    public function someMethod($items)
    {
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
final class SomeClass
{
    /**
     * @param \Doctrine\Common\Collections\Collection|null $items
     */
    public function someMethod($items)
    {
    }
}"#,
        );
    }

    #[test]
    fn drops_null_when_the_param_is_a_native_collection() {
        assert_rule(
            &NarrowParamUnionToCollection,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @param Collection<AnyEntity>|AnyEntity[]|null $items
     */
    public function someMethod(Collection $items)
    {
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @param \Doctrine\Common\Collections\Collection<int, AnyEntity> $items
     */
    public function someMethod(Collection $items)
    {
    }
}"#,
        );
    }

    #[test]
    fn turns_an_iterable_of_a_native_collection_into_a_collection() {
        assert_rule(
            &NarrowParamUnionToCollection,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @param ?iterable<AnyEntity> $items
     */
    public function someMethod(Collection $items)
    {
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @param \Doctrine\Common\Collections\Collection<int, AnyEntity> $items
     */
    public function someMethod(Collection $items)
    {
    }
}"#,
        );
    }

    #[test]
    fn unwraps_a_nullable_collection_of_a_native_collection() {
        assert_rule(
            &NarrowParamUnionToCollection,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @param ?Collection<AnyEntity> $items
     */
    public function someMethod(Collection $items)
    {
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @param Collection<int, AnyEntity> $items
     */
    public function someMethod(Collection $items)
    {
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_nullable_collection_of_an_untyped_param_alone() {
        let source = r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @param ?Collection<AnyEntity> $items
     */
    public function someMethod($items)
    {
    }
}"#;
        assert_rule(&NarrowParamUnionToCollection, source, source);
    }

    #[test]
    fn leaves_a_plain_array_alone() {
        let source = r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @param string[] $items
     */
    public function someMethod($items)
    {
    }
}"#;
        assert_rule(&NarrowParamUnionToCollection, source, source);
    }
}
