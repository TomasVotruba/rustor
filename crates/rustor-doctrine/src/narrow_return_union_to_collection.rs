//! Narrows a `@return` union of a Collection with an array, iterable or
//! ArrayCollection to a generic Collection, and drops null from a nullable
//! native Collection return type - port of Rector's
//! NarrowReturnUnionToCollectionRector.
//!
//! Beyond Rector the native type stays when the method returns null, sits on an
//! interface, or a related declaration may break: an ancestor declaring the
//! method or a subclass overriding it. A docblock class name must resolve to
//! Doctrine's Collection or ArrayCollection.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Node, StmtClassMethod};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::method_leading_token_mut;
use rustor_base::rule::internal::docclass;
use rustor_base::rule::internal::doctrine::{
    COLLECTION_CLASS, each_method, each_method_mut, is_name, is_null_type, keep_union_members, narrow_collection_union,
    return_locked, rewrite_doc_tags,
};
use rustor_base::rule::internal::funccall::is_constant;
use rustor_base::rule::internal::methodreturn::file_registry;
use rustor_base::rule::internal::nodewalk::{clone, inspect};
use rustor_base::rule::internal::snippet;

/// Narrows the return unions.
#[derive(Default)]
pub struct NarrowReturnUnionToCollection {
    class_registry: Option<Arc<Registry>>,
}

impl NarrowReturnUnionToCollection {
    pub fn new() -> Self {
        Self::default()
    }

    /// Proves against project-wide data that no related class declares the
    /// method.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        NarrowReturnUnionToCollection {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for NarrowReturnUnionToCollection {
    fn name(&self) -> &'static str {
        "doctrine-narrow-return-union-to-collection"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let imports = docclass::collect(root);
        let mut narrowable = HashSet::new();
        {
            let owned;
            let class_registry = match &self.class_registry {
                Some(class_registry) => &**class_registry,
                None => {
                    owned = file_registry(root);
                    &owned
                }
            };
            each_method(root, &mut |class_like, method| {
                if method.return_type.is_some()
                    && !returns_null(method)
                    && !return_locked(Some(class_like), method, Some(class_registry))
                {
                    narrowable.insert(std::ptr::from_ref(method) as usize);
                }
            });
        }

        let mut changed = false;
        each_method_mut(root, &mut |method| {
            let native_collection = is_name(method.return_type.as_ref(), COLLECTION_CLASS);
            if let Some(carrier) = method_leading_token_mut(method) {
                changed |= rewrite_doc_tags(arena, carrier, &mut |tag| {
                    tag.name == "@return" && tag.first && narrow_collection_union(tag, native_collection, &imports)
                });
            }
            if !narrowable.contains(&(std::ptr::from_ref::<StmtClassMethod<'a>>(method) as usize)) {
                return;
            }
            let narrowed = match &method.return_type {
                Some(return_type @ Node::Nullable(nullable)) if is_name(nullable.expr.as_ref(), COLLECTION_CLASS) => {
                    nullable
                        .expr
                        .as_ref()
                        .map(|inner| snippet::replacement(arena, clone(arena, inner), return_type))
                }
                Some(Node::Union(union)) => {
                    let members = union.types.as_deref().unwrap_or_default();
                    if members.iter().any(|member| is_name(Some(member), COLLECTION_CLASS)) {
                        keep_union_members(arena, union, &mut |member| !is_null_type(member))
                    } else {
                        None
                    }
                }
                _ => None,
            };
            if let Some(narrowed) = narrowed {
                method.return_type = Some(narrowed);
                changed = true;
            }
        });
        changed
    }
}

/// Whether the method body returns null or nothing.
fn returns_null(method: &StmtClassMethod<'_>) -> bool {
    let Some(body) = &method.stmt else {
        return false;
    };
    let mut found = false;
    inspect(body, &mut |node| {
        match node {
            Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => {
                return false;
            }
            Node::StmtReturn(statement) if statement.expr.as_ref().is_none_or(|expr| is_constant(expr, "null")) => {
                found = true;
            }
            _ => {}
        }
        !found
    });
    found
}

#[cfg(test)]
mod tests {
    use super::NarrowReturnUnionToCollection;
    use rustor_base::testing::assert_rule;

    #[test]
    fn narrows_arraycollection_and_array() {
        assert_rule(
            &NarrowReturnUnionToCollection::new(),
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
final class SomeClass
{
    /**
     * @return ArrayCollection|array
     */
    public function someMethod()
    {
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
final class SomeClass
{
    /**
     * @return \Doctrine\Common\Collections\Collection
     */
    public function someMethod()
    {
    }
}"#,
        );
    }

    #[test]
    fn narrows_collection_and_an_array_of_strings() {
        assert_rule(
            &NarrowReturnUnionToCollection::new(),
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @return Collection|string[]
     */
    public function someMethod()
    {
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @return \Doctrine\Common\Collections\Collection<int, string>
     */
    public function someMethod()
    {
    }
}"#,
        );
    }

    #[test]
    fn drops_null_from_the_docblock_of_a_native_collection() {
        assert_rule(
            &NarrowReturnUnionToCollection::new(),
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @return Collection<int, AnyEntity>|null
     */
    public function someMethod(): Collection
    {
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @return Collection<int, AnyEntity>
     */
    public function someMethod(): Collection
    {
    }
}"#,
        );
    }

    #[test]
    fn drops_null_from_a_native_nullable_collection() {
        assert_rule(
            &NarrowReturnUnionToCollection::new(),
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @return Collection<int, AnyEntity>
     */
    public function someMethod(): ?Collection
    {
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @return Collection<int, AnyEntity>
     */
    public function someMethod(): Collection
    {
    }
}"#,
        );
    }

    #[test]
    fn drops_null_from_a_native_union() {
        assert_rule(
            &NarrowReturnUnionToCollection::new(),
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @return Collection<int, AnyEntity>
     */
    public function someMethod(): Collection|null
    {
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @return Collection<int, AnyEntity>
     */
    public function someMethod(): Collection
    {
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_nullable_return_when_the_method_returns_null() {
        let source = r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @return Collection<int, AnyEntity>
     */
    public function someMethod(): ?Collection
    {
        return null;
    }
}"#;
        assert_rule(&NarrowReturnUnionToCollection::new(), source, source);
    }

    #[test]
    fn keeps_a_nullable_return_a_subclass_may_override() {
        let source = r#"<?php
use Doctrine\Common\Collections\Collection;
class SomeClass
{
    /**
     * @return Collection<int, AnyEntity>
     */
    public function someMethod(): ?Collection
    {
    }
}
final class ChildClass extends SomeClass
{
    public function someMethod(): ?Collection
    {
        return null;
    }
}"#;
        assert_rule(&NarrowReturnUnionToCollection::new(), source, source);
    }
}
