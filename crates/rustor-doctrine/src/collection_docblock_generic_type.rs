//! Documents the item type of a Collection a method builds and returns: a method declaring `: Collection` that fills
//! `$collection = new ArrayCollection()` with `$collection->add(new Item())` and returns it gains
//! `@return \...\Collection<int, \...\Item>`. Unlike Rector it reads only add() calls on the returned variable, needs
//! every added value's class, and replaces a `@return Collection|Item[]` tag in place. Any other @return tag is left.

use std::sync::Arc;

use php_parser::ast::{ExprAssign, ExprMethodCall, Node, StmtClassMethod, StmtReturn};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::arraydoc::set_tag_type;
use rustor_base::rule::internal::docblock::{self, add_tags, method_leading_token, method_leading_token_mut};
use rustor_base::rule::internal::docclass::{self, Imports};
use rustor_base::rule::internal::doctrine::{
    ARRAY_COLLECTION_CLASS, COLLECTION_CLASS, DocType, DocTypeKind, doc_comment, keyed_generic_collection, tag_type,
};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::scope::{Scope, is_anonymous_class, walk};
use rustor_base::rule::internal::types::Types;
use rustor_base::rule::internal::variablescope::has_hidden_access;

/// Adds the `@return` generic of the Collection a method fills with one class.
#[derive(Default)]
pub struct CollectionDocblockGenericType {
    class_registry: Option<Arc<Registry>>,
}

impl CollectionDocblockGenericType {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        CollectionDocblockGenericType {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for CollectionDocblockGenericType {
    fn name(&self) -> &'static str {
        "doctrine-collection-docblock-generic-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut methods = Vec::new();
        {
            let imports = docclass::collect(root);
            let resolver = context.object_types(root, self.class_registry.as_deref());
            walk(root, &mut |node, scope| {
                let Node::StmtClassMethod(method) = node else {
                    return;
                };
                if !method
                    .return_type
                    .as_ref()
                    .and_then(resolved_name)
                    .is_some_and(|name| name.eq_ignore_ascii_case(COLLECTION_CLASS))
                {
                    return;
                }
                let Some(body @ Node::StmtStmtList(_)) = method.stmt.as_ref() else {
                    return;
                };
                if has_hidden_access(body) {
                    return;
                }
                let method_scope = Scope {
                    function: Some(node),
                    ..scope.clone()
                };
                let Some(item_class) = added_class(&resolver, body, &method_scope) else {
                    return;
                };
                let has_return_tag = docblock::parse(doc_comment(node)).return_tag.is_some();
                if has_return_tag
                    && !is_less_precise(
                        &tag_type(method_leading_token(method), "@return", ""),
                        &item_class,
                        &imports,
                    )
                {
                    return;
                }
                methods.push((
                    &**method as *const StmtClassMethod<'_> as usize,
                    keyed_generic_collection("int", &item_class),
                    has_return_tag,
                ));
            });
        }
        if methods.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClassMethod(method) = node
                && let Some((_, collection_type, has_return_tag)) = methods
                    .iter()
                    .find(|(address, _, _)| *address == &**method as *const StmtClassMethod<'_> as usize)
            {
                let carrier = method_leading_token_mut(method);
                changed |= if *has_return_tag {
                    set_tag_type(arena, carrier, "@return", "", collection_type)
                } else {
                    add_tags(arena, carrier, &[format!("@return {collection_type}")])
                };
            }
            true
        });
        changed
    }
}

/// Whether a `@return` type says no more than the generic Collection of the item class: a Collection or
/// ArrayCollection without generics, an array of that class, or a union of those.
fn is_less_precise(type_text: &str, item_class: &str, imports: &Imports) -> bool {
    let Some(doc_type) = DocType::parse(type_text) else {
        return false;
    };
    let is_class = |doc_type: &DocType, classes: &[&str]| {
        doc_type.kind == DocTypeKind::Identifier
            && imports
                .resolve(&doc_type.name)
                .is_some_and(|name| classes.iter().any(|class| name.eq_ignore_ascii_case(class)))
    };
    let members = match doc_type.kind {
        DocTypeKind::Union => doc_type.types.as_slice(),
        _ => std::slice::from_ref(&doc_type),
    };
    members.iter().all(|member| match member.kind {
        DocTypeKind::Array => is_class(&member.types[0], &[item_class]),
        _ => is_class(member, &[COLLECTION_CLASS, ARRAY_COLLECTION_CLASS]),
    })
}

/// The single class of the items a method adds to the fresh ArrayCollection it returns. The variable must be
/// assigned once, returned by the sole return, and otherwise only receive add() calls.
fn added_class<'t, 'a>(resolver: &Types<'_>, body: &'t Node<'a>, scope: &Scope<'t, 'a>) -> Option<String> {
    let mut assigns: Vec<&ExprAssign<'_>> = Vec::new();
    let mut returns: Vec<&StmtReturn<'_>> = Vec::new();
    let mut add_calls: Vec<&ExprMethodCall<'_>> = Vec::new();
    inspect(body, &mut |node| {
        match node {
            Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => {
                return false;
            }
            Node::ExprAssign(assign) => assigns.push(assign),
            Node::StmtReturn(returned) => returns.push(returned),
            Node::ExprMethodCall(call) => add_calls.push(call),
            _ => {}
        }
        true
    });
    // a nested closure may use the variable too, so every one counts
    let mut variables = Vec::new();
    inspect(body, &mut |node| {
        if matches!(node, Node::ExprVariable(_)) {
            variables.push(node);
        }
        true
    });
    let [returned] = returns.as_slice() else {
        return None;
    };
    let returned_variable @ Node::ExprVariable(returned_typed) = returned.expr.as_ref()? else {
        return None;
    };
    let name = identifier_name(returned_typed.name.as_ref())?;

    let mut fresh = None;
    for assign in assigns {
        if is_variable(assign.var.as_ref(), name) {
            if fresh.is_some() {
                return None;
            }
            fresh = Some(assign);
        }
    }
    let fresh = fresh?;
    let Some(Node::ExprNew(new)) = fresh.expr.as_ref() else {
        return None;
    };
    if new.args.as_ref().is_some_and(|args| !args.is_empty())
        || !new
            .class
            .as_ref()
            .and_then(resolved_name)
            .is_some_and(|name| name.eq_ignore_ascii_case(ARRAY_COLLECTION_CLASS))
    {
        return None;
    }

    let mut allowed: Vec<usize> = vec![address(fresh.var.as_ref()?), address(returned_variable)];
    let mut classes: Vec<String> = Vec::new();
    for call in add_calls {
        let Some(method_name) = identifier_name(call.method.as_ref()) else {
            continue;
        };
        if !is_variable(call.var.as_ref(), name) {
            continue;
        }
        let arguments = call.args.as_deref().unwrap_or_default();
        if !method_name.eq_ignore_ascii_case("add") || arguments.len() != 1 {
            return None;
        }
        let Node::Argument(argument) = &arguments[0] else {
            return None;
        };
        if argument.variadic_tkn.is_some() || argument.name.is_some() {
            return None;
        }
        let names = resolver.object_types(argument.expr.as_ref()?, scope)?;
        let [class_name] = names.as_slice() else {
            return None;
        };
        if is_anonymous_class(class_name) {
            return None;
        }
        allowed.push(address(call.var.as_ref()?));
        if !classes.iter().any(|class| class.eq_ignore_ascii_case(class_name)) {
            classes.push(class_name.clone());
        }
    }
    if variables
        .iter()
        .any(|variable| is_variable(Some(variable), name) && !allowed.contains(&address(variable)))
    {
        return None;
    }
    match classes.as_slice() {
        [class_name] => Some(class_name.clone()),
        _ => None,
    }
}

fn address(node: &Node<'_>) -> usize {
    node as *const Node<'_> as usize
}

fn is_variable(node: Option<&Node<'_>>, name: &str) -> bool {
    matches!(node, Some(Node::ExprVariable(variable)) if identifier_name(variable.name.as_ref()) == Some(name))
}

#[cfg(test)]
mod tests {
    use super::CollectionDocblockGenericType;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&CollectionDocblockGenericType::new(), source, expected);
    }

    #[test]
    fn documents_the_added_class() {
        check(
            r#"<?php
namespace App;
use Doctrine\Common\Collections\Collection;
use Doctrine\Common\Collections\ArrayCollection;
final class Builder
{
    public function getItems(): Collection
    {
        $collection = new ArrayCollection();
        $collection->add(new House());
        $collection->add(new House());

        return $collection;
    }
}"#,
            r#"<?php
namespace App;
use Doctrine\Common\Collections\Collection;
use Doctrine\Common\Collections\ArrayCollection;
final class Builder
{
    /**
     * @return \Doctrine\Common\Collections\Collection<int, \App\House>
     */
    public function getItems(): Collection
    {
        $collection = new ArrayCollection();
        $collection->add(new House());
        $collection->add(new House());

        return $collection;
    }
}"#,
        );
    }

    #[test]
    fn skips_a_different_variable_returned() {
        check(
            r#"<?php
namespace App;
use Doctrine\Common\Collections\Collection;
use Doctrine\Common\Collections\ArrayCollection;
final class Builder
{
    public function getItems(): Collection
    {
        $collection = new ArrayCollection();
        $collection->add(new House());
        $other = [];

        return $other;
    }
}"#,
            r#"<?php
namespace App;
use Doctrine\Common\Collections\Collection;
use Doctrine\Common\Collections\ArrayCollection;
final class Builder
{
    public function getItems(): Collection
    {
        $collection = new ArrayCollection();
        $collection->add(new House());
        $other = [];

        return $other;
    }
}"#,
        );
    }

    #[test]
    fn skips_a_collection_nothing_is_added_to() {
        check(
            r#"<?php
namespace App;
use Doctrine\Common\Collections\Collection;
use Doctrine\Common\Collections\ArrayCollection;
final class Builder
{
    public function getItems(): Collection
    {
        $collection = new ArrayCollection();

        return $collection;
    }
}"#,
            r#"<?php
namespace App;
use Doctrine\Common\Collections\Collection;
use Doctrine\Common\Collections\ArrayCollection;
final class Builder
{
    public function getItems(): Collection
    {
        $collection = new ArrayCollection();

        return $collection;
    }
}"#,
        );
    }

    #[test]
    fn skips_mixed_item_classes() {
        check(
            r#"<?php
namespace App;
use Doctrine\Common\Collections\Collection;
use Doctrine\Common\Collections\ArrayCollection;
final class Builder
{
    public function getItems(): Collection
    {
        $collection = new ArrayCollection();
        $collection->add(new House());
        $collection->add(new Flat());

        return $collection;
    }
}"#,
            r#"<?php
namespace App;
use Doctrine\Common\Collections\Collection;
use Doctrine\Common\Collections\ArrayCollection;
final class Builder
{
    public function getItems(): Collection
    {
        $collection = new ArrayCollection();
        $collection->add(new House());
        $collection->add(new Flat());

        return $collection;
    }
}"#,
        );
    }

    #[test]
    fn skips_a_collection_a_closure_fills() {
        check(
            r#"<?php
namespace App;
use Doctrine\Common\Collections\Collection;
use Doctrine\Common\Collections\ArrayCollection;
final class Builder
{
    public function getItems(): Collection
    {
        $collection = new ArrayCollection();
        $collection->add(new House());
        array_map(fn ($item) => $collection->add($item), []);

        return $collection;
    }
}"#,
            r#"<?php
namespace App;
use Doctrine\Common\Collections\Collection;
use Doctrine\Common\Collections\ArrayCollection;
final class Builder
{
    public function getItems(): Collection
    {
        $collection = new ArrayCollection();
        $collection->add(new House());
        array_map(fn ($item) => $collection->add($item), []);

        return $collection;
    }
}"#,
        );
    }

    /// A method filled with House items, under the docblock.
    fn documented(docblock: &str) -> String {
        format!(
            r#"<?php
namespace App;
use Doctrine\Common\Collections\Collection;
use Doctrine\Common\Collections\ArrayCollection;
final class Builder
{{
    /**
{docblock}
     */
    public function getItems(): Collection
    {{
        $collection = new ArrayCollection();
        $collection->add(new House());

        return $collection;
    }}
}}"#
        )
    }

    #[test]
    fn replaces_a_less_precise_return_tag() {
        for return_type in [
            "Collection|House[]",
            "House[]|Collection",
            "ArrayCollection|\\App\\House[]",
            "House[]",
            "Collection",
            "\\Doctrine\\Common\\Collections\\Collection",
        ] {
            check(
                &documented(&format!(
                    "     * Builds them.\n     *\n     * @return {return_type} all the houses"
                )),
                &documented(
                    "     * Builds them.\n     *\n     * @return \\Doctrine\\Common\\Collections\\Collection<int, \\App\\House> all the houses",
                ),
            );
        }
    }

    #[test]
    fn skips_other_return_tags() {
        for return_type in [
            "Collection<int, House>",
            "Collection<string, House>",
            "Collection<int, HouseInterface>",
            "Collection|HouseInterface[]",
            "Collection|House[]|null",
            "HouseCollection",
            "mixed",
        ] {
            let source = documented(&format!("     * @return {return_type}"));
            check(&source, &source);
        }
    }

    #[test]
    fn skips_repeated_return_tags() {
        let source = documented("     * @return Collection\n     * @return House[]");
        check(&source, &source);
    }
}
