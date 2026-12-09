//! Documents a public getter returning a Collection property with the property's generic `@var` type, a port of
//! Rector's ReturnCollectionDocblockRector: `return $this->items;` with `@var Collection<int, string>` on the
//! property gets `@return \Doctrine\Common\Collections\Collection<int, string>`, unless it already has a generic one.

use std::collections::HashMap;

use php_parser::ast::{Node, StmtClass, StmtClassMethod};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::arraydoc::{set_tag_type, tag_type};
use rustor_base::rule::internal::docblock::{
    doc_comment, method_leading_token, method_leading_token_mut, property_leading_token,
};
use rustor_base::rule::internal::docclass::{self, Imports};
use rustor_base::rule::internal::doctrine::{
    ARRAY_COLLECTION_CLASS, COLLECTION_CLASS, DocType, DocTypeKind, each_method, is_doc_class, is_name, node_address,
    rewrite_doc_comment,
};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::propertyinit::{has_modifier, this_property_name, variable_name};

/// Documents the Collection getters.
#[derive(Default)]
pub struct ReturnCollectionDocblock;

impl Rule for ReturnCollectionDocblock {
    fn name(&self) -> &'static str {
        "doctrine-return-collection-docblock"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut documented: HashMap<usize, String> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let imports = docclass::collect(tree);
            each_method(tree, &mut |class_like, method| {
                let Node::StmtClass(class) = class_like else {
                    return;
                };
                if let Some(var_type) = return_type(class, method, &imports) {
                    documented.insert(std::ptr::from_ref(&method.attributes) as usize, var_type);
                }
            });
        }
        if documented.is_empty() {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let address = node_address(node);
            if let Node::StmtClassMethod(method) = node
                && let Some(var_type) = documented.remove(&address)
            {
                changed |= set_tag_type(arena, method_leading_token_mut(method), "@return", "", &var_type);
            }
            true
        });
        changed
    }
}

/// The `@return` type a public getter returning a generic Collection property gets.
fn return_type(class: &StmtClass<'_>, method: &StmtClassMethod<'_>, imports: &Imports) -> Option<String> {
    let modifiers = method.modifiers.as_deref();
    if has_modifier(modifiers, "abstract") || has_modifier(modifiers, "private") || has_modifier(modifiers, "protected")
    {
        return None;
    }
    let Some(Node::StmtStmtList(body)) = method.stmt.as_ref() else {
        return None;
    };
    let Some([Node::StmtReturn(return_statement)]) = body.stmts.as_deref() else {
        return None;
    };
    let property_name = this_property_name(return_statement.expr.as_ref()).filter(|name| !name.is_empty())?;
    let var_type = generic_collection_var(class, property_name, imports)?;
    let return_type = tag_type(method_leading_token(method), "@return", "")?;
    if !return_type.is_empty() && DocType::parse(&return_type).is_none_or(|parsed| parsed.kind == DocTypeKind::Generic)
    {
        return None;
    }
    Some(var_type)
}

/// The fully qualified generic Collection type the first `@var` of the class's property names.
fn generic_collection_var(class: &StmtClass<'_>, property_name: &str, imports: &Imports) -> Option<String> {
    for statement in class.stmts.iter().flatten() {
        let Node::StmtPropertyList(property) = statement else {
            continue;
        };
        let Some([Node::StmtProperty(declared)]) = property.props.as_deref() else {
            continue;
        };
        if variable_name(declared.var.as_ref()) != Some(property_name) {
            continue;
        }
        if property.r#type.is_some()
            && !is_name(property.r#type.as_ref(), COLLECTION_CLASS)
            && !is_name(property.r#type.as_ref(), ARRAY_COLLECTION_CLASS)
        {
            return None;
        }
        let (_, comment) = doc_comment(Some(property_leading_token(property)?))?;
        let mut found = None;
        rewrite_doc_comment(comment, &mut |tag| {
            if tag.name == "@var" && tag.first {
                found = Some(tag.r#type.clone());
            }
            false
        });
        let found = found.filter(|found| found.kind == DocTypeKind::Generic)?;
        if !is_doc_class(&found.name, COLLECTION_CLASS, imports)
            && !is_doc_class(&found.name, ARRAY_COLLECTION_CLASS, imports)
        {
            return None;
        }
        return Some(found.fully_qualify(imports)?.to_string());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::ReturnCollectionDocblock;
    use rustor_base::testing::assert_rule;

    fn assert_applies(source: &str, expected: &str) {
        assert_rule(&ReturnCollectionDocblock, source, expected);
    }

    #[test]
    fn adds_the_return_of_a_getter() {
        assert_applies(
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @var Collection<int, string>
     */
    public $items;

    public function getItems(): Collection
    {
        return $this->items;
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @var Collection<int, string>
     */
    public $items;

    /**
     * @return \Doctrine\Common\Collections\Collection<int, string>
     */
    public function getItems(): Collection
    {
        return $this->items;
    }
}"#,
        );
    }

    #[test]
    fn replaces_a_non_generic_return() {
        assert_applies(
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @var Collection<int, string>
     */
    public $items;

    /**
     * @return Collection|string[]
     */
    public function getItems()
    {
        return $this->items;
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @var Collection<int, string>
     */
    public $items;

    /**
     * @return \Doctrine\Common\Collections\Collection<int, string>
     */
    public function getItems()
    {
        return $this->items;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_generic_return_alone() {
        let source = r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @var Collection<int, string>
     */
    public $items;

    /**
     * @return Collection<int, string>
     */
    public function getItems(): Collection
    {
        return $this->items;
    }
}"#;
        assert_applies(source, source);
    }

    #[test]
    fn leaves_a_nullable_native_property_alone() {
        let source = r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @var Collection<int, string>
     */
    public ?Collection $items;

    public function getItems(): Collection
    {
        return $this->items;
    }
}"#;
        assert_applies(source, source);
    }

    #[test]
    fn leaves_a_getter_of_an_array_property_alone() {
        let source = r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @var array<int, string>
     */
    public $items;

    public function getItems(): Collection
    {
        return $this->items;
    }
}"#;
        assert_applies(source, source);
    }

    #[test]
    fn leaves_a_private_getter_alone() {
        let source = r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @var Collection<int, string>
     */
    public $items;

    private function getItems(): Collection
    {
        return $this->items;
    }
}"#;
        assert_applies(source, source);
    }
}
