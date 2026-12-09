//! Widens ArrayCollection to the Collection interface in native types and
//! docblocks - port of Rector's NarrowArrayCollectionToCollectionRector.
//! Parameter, return and property types change, as do the `@param`, `@return`
//! and `@var` tags; a union that already holds Collection drops
//! ArrayCollection, and a return union drops `array` too.
//!
//! Beyond Rector a native type stays when a related declaration may break: an
//! ancestor or interface declaring the method, a subclass overriding it, or a
//! property an ancestor or subclass may redeclare. A return union keeps `array`
//! when the method returns an array literal or sits on an interface, and a
//! docblock name must resolve to Doctrine's ArrayCollection.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Arena, Node, StmtClassMethod, StmtPropertyList};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::{method_leading_token_mut, property_leading_token_mut};
use rustor_base::rule::internal::docclass::{self, Imports};
use rustor_base::rule::internal::doctrine::{
    ARRAY_COLLECTION_CLASS, COLLECTION_CLASS, DocTag, DocType, DocTypeKind, each_method, each_method_mut,
    is_doc_class_spelled, is_identifier_type, is_name, keep_union_members, property_locked, return_locked,
    rewrite_doc_tags, signature_locked,
};
use rustor_base::rule::internal::methodreturn::file_registry;
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, leading_token};

/// Narrows ArrayCollection to Collection.
#[derive(Default)]
pub struct NarrowArrayCollectionToCollection {
    class_registry: Option<Arc<Registry>>,
}

impl NarrowArrayCollectionToCollection {
    pub fn new() -> Self {
        Self::default()
    }

    /// Proves against project-wide data that no related class declares the
    /// method or property.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        NarrowArrayCollectionToCollection {
            class_registry: Some(class_registry),
        }
    }
}

/// What the signature of a method may change: none when it is locked, else
/// whether a return union may drop `array`.
type MethodChanges = HashMap<usize, bool>;

impl Rule for NarrowArrayCollectionToCollection {
    fn name(&self) -> &'static str {
        "doctrine-narrow-array-collection-to-collection"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let imports = docclass::collect(root);
        let mut methods = MethodChanges::new();
        let mut unlocked_properties = Vec::new();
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
                if !signature_locked(Some(class_like), method, Some(class_registry)) {
                    let drop_array = !returns_array_literal(method)
                        && !return_locked(Some(class_like), method, Some(class_registry));
                    methods.insert(std::ptr::from_ref(method) as usize, drop_array);
                }
            });
            inspect(root, &mut |node| {
                if let Node::StmtClass(class) = node {
                    for statement in class.stmts.iter().flatten() {
                        if let Node::StmtPropertyList(list) = statement
                            && list.r#type.is_some()
                            && !property_locked(class, &property_name(list), class_registry)
                        {
                            unlocked_properties.push(std::ptr::from_ref(&**list) as usize);
                        }
                    }
                }
                true
            });
        }

        let mut changed = false;
        each_method_mut(root, &mut |method| {
            let address = std::ptr::from_ref::<StmtClassMethod<'a>>(method) as usize;
            if let Some(&drop_array) = methods.get(&address) {
                for parameter in method.params.iter_mut().flatten() {
                    if let Node::Parameter(parameter) = parameter
                        && let Some(type_node) = &mut parameter.r#type
                    {
                        changed |= narrow_native_type(arena, type_node, false);
                    }
                }
                if let Some(return_type) = &mut method.return_type {
                    changed |= narrow_native_type(arena, return_type, drop_array);
                }
            }
            if let Some(carrier) = method_leading_token_mut(method) {
                changed |= rewrite_doc_tags(arena, carrier, &mut |tag| {
                    if tag.name != "@param" && (tag.name != "@return" || !tag.first) {
                        return false;
                    }
                    narrow_doc_type(tag, &imports)
                });
            }
        });

        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            for statement in class.stmts.iter_mut().flatten() {
                let Node::StmtPropertyList(list) = statement else {
                    continue;
                };
                let address = std::ptr::from_ref::<StmtPropertyList<'a>>(list) as usize;
                if unlocked_properties.contains(&address)
                    && let Some(type_node) = &mut list.r#type
                {
                    changed |= narrow_native_type(arena, type_node, false);
                }
                if let Some(carrier) = property_leading_token_mut(list) {
                    changed |= rewrite_doc_tags(arena, carrier, &mut |tag| {
                        tag.name == "@var" && tag.first && narrow_doc_type(tag, &imports)
                    });
                }
            }
            true
        });
        changed
    }
}

/// Narrows ArrayCollection in a native type, leaving it as it was otherwise; reports a change.
fn narrow_native_type<'a>(arena: &'a Arena, type_node: &mut Node<'a>, drop_array: bool) -> bool {
    match type_node {
        Node::Nullable(nullable) => nullable.expr.as_mut().is_some_and(|inner| narrow_name(arena, inner)),
        Node::Union(union) => {
            let members = union.types.as_deref().unwrap_or_default();
            if members.iter().any(|member| is_name(Some(member), COLLECTION_CLASS)) {
                let kept = keep_union_members(arena, union, &mut |member| {
                    !is_array_collection(member) && (!drop_array || !is_identifier_type(member, "array"))
                });
                let Some(kept) = kept else {
                    return false;
                };
                *type_node = kept;
                return true;
            }
            let mut changed = false;
            for member in union.types.iter_mut().flatten() {
                changed |= narrow_name(arena, member);
            }
            changed
        }
        _ => narrow_name(arena, type_node),
    }
}

/// Replaces an ArrayCollection name by `\Doctrine\Common\Collections\Collection`.
fn narrow_name<'a>(arena: &'a Arena, type_node: &mut Node<'a>) -> bool {
    if !is_array_collection(type_node) {
        return false;
    }
    let trivia = leading_token(type_node).and_then(|token| token.free_floating);
    *type_node = fully_qualified_name(arena, COLLECTION_CLASS, trivia);
    true
}

fn is_array_collection(type_node: &Node<'_>) -> bool {
    is_name(Some(type_node), ARRAY_COLLECTION_CLASS)
}

/// Narrows the first ArrayCollection of a tag type, the whole type, a generic
/// base or a union member.
fn narrow_doc_type(tag: &mut DocTag, imports: &Imports) -> bool {
    if narrow_doc_member(&mut tag.r#type, imports) {
        return true;
    }
    tag.r#type.kind == DocTypeKind::Union
        && tag
            .r#type
            .types
            .iter_mut()
            .any(|member| narrow_doc_member(member, imports))
}

fn narrow_doc_member(doc_type: &mut DocType, imports: &Imports) -> bool {
    if doc_type.kind != DocTypeKind::Identifier && doc_type.kind != DocTypeKind::Generic {
        return false;
    }
    if !is_doc_class_spelled(&doc_type.name, ARRAY_COLLECTION_CLASS, imports) {
        return false;
    }
    doc_type.name = format!("\\{COLLECTION_CLASS}");
    doc_type.raw.clear();
    true
}

fn returns_array_literal(method: &StmtClassMethod<'_>) -> bool {
    let Some(body) = &method.stmt else {
        return false;
    };
    let mut found = false;
    inspect(body, &mut |node| {
        match node {
            Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => {
                return false;
            }
            Node::StmtReturn(statement) => {
                if matches!(statement.expr, Some(Node::ExprArray(_))) {
                    found = true;
                }
            }
            _ => {}
        }
        !found
    });
    found
}

fn property_name(list: &StmtPropertyList<'_>) -> String {
    let Some(Node::StmtProperty(property)) = list.props.as_deref().unwrap_or_default().first() else {
        return String::new();
    };
    let Some(Node::ExprVariable(variable)) = &property.var else {
        return String::new();
    };
    let Some(Node::Identifier(identifier)) = &variable.name else {
        return String::new();
    };
    let name = text(identifier.value);
    name.get(1..).unwrap_or_default().to_string()
}

#[cfg(test)]
mod tests {
    use super::NarrowArrayCollectionToCollection;
    use rustor_base::testing::assert_rule;

    #[test]
    fn narrows_a_return_type() {
        assert_rule(
            &NarrowArrayCollectionToCollection::new(),
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
final class SomeClass
{
    public function someMethod($items): ArrayCollection
    {
        return new ArrayCollection([1, 2, 3]);
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
final class SomeClass
{
    public function someMethod($items): \Doctrine\Common\Collections\Collection
    {
        return new ArrayCollection([1, 2, 3]);
    }
}"#,
        );
    }

    #[test]
    fn narrows_a_nullable_param_type() {
        assert_rule(
            &NarrowArrayCollectionToCollection::new(),
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
final class SomeClass
{
    public function someMethod(?ArrayCollection $items): void
    {
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
final class SomeClass
{
    public function someMethod(?\Doctrine\Common\Collections\Collection $items): void
    {
    }
}"#,
        );
    }

    #[test]
    fn drops_array_from_a_return_union_holding_collection() {
        assert_rule(
            &NarrowArrayCollectionToCollection::new(),
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    public function someMethod(): Collection|array
    {
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    public function someMethod(): Collection
    {
    }
}"#,
        );
    }

    #[test]
    fn keeps_array_in_a_return_union_when_an_array_is_returned() {
        let source = r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    public function someMethod(): Collection|array
    {
        return [];
    }
}"#;
        assert_rule(&NarrowArrayCollectionToCollection::new(), source, source);
    }

    #[test]
    fn drops_arraycollection_from_a_property_union_holding_collection() {
        assert_rule(
            &NarrowArrayCollectionToCollection::new(),
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    private ArrayCollection|Collection|null $items;
}"#,
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    private Collection|null $items;
}"#,
        );
    }

    #[test]
    fn narrows_the_docblock_tags() {
        assert_rule(
            &NarrowArrayCollectionToCollection::new(),
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
final class SomeClass
{
    /**
     * @var ArrayCollection<string>|string[]
     */
    private $items;

    /**
     * @param ArrayCollection|string[] $items
     * @return ArrayCollection<int, string>
     */
    public function something($items)
    {
        return $items;
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
final class SomeClass
{
    /**
     * @var \Doctrine\Common\Collections\Collection<string>|string[]
     */
    private $items;

    /**
     * @param \Doctrine\Common\Collections\Collection|string[] $items
     * @return \Doctrine\Common\Collections\Collection<int, string>
     */
    public function something($items)
    {
        return $items;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_param_default_alone() {
        let source = r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    public function someMethod(?Collection $item = new ArrayCollection()): void
    {
    }
}"#;
        assert_rule(&NarrowArrayCollectionToCollection::new(), source, source);
    }

    #[test]
    fn leaves_a_method_a_subclass_overrides_alone() {
        let source = r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
class SomeClass
{
    public function someMethod(ArrayCollection $items): void
    {
    }
}
final class ChildClass extends SomeClass
{
    public function someMethod(ArrayCollection $items): void
    {
    }
}"#;
        assert_rule(&NarrowArrayCollectionToCollection::new(), source, source);
    }
}
