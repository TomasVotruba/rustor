//! Documents the item type of a Collection a method builds and returns: a method declaring `: Collection` that fills
//! `$collection = new ArrayCollection()` with `$collection->add(new Item())` and returns it gains
//! `@return \...\Collection<int, \...\Item>`. Unlike Rector it reads only add() calls on the returned variable, needs
//! every added value's class, and leaves a method that already has a @return tag.

use std::sync::Arc;

use php_parser::ast::{ExprAssign, ExprMethodCall, Node, StmtClassMethod, StmtReturn};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::{self, add_tags, method_leading_token_mut};
use rustor_base::rule::internal::doctrine::{ARRAY_COLLECTION_CLASS, COLLECTION_CLASS, doc_comment};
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
                if has_hidden_access(body) || docblock::parse(doc_comment(node)).return_tag.is_some() {
                    return;
                }
                let method_scope = Scope {
                    function: Some(node),
                    ..scope.clone()
                };
                if let Some(item_class) = added_class(&resolver, body, &method_scope) {
                    methods.push((&**method as *const StmtClassMethod<'_> as usize, item_class));
                }
            });
        }
        if methods.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClassMethod(method) = node
                && let Some((_, item_class)) = methods
                    .iter()
                    .find(|(address, _)| *address == &**method as *const StmtClassMethod<'_> as usize)
            {
                changed |= add_tags(
                    arena,
                    method_leading_token_mut(method),
                    &[format!("@return \\{COLLECTION_CLASS}<int, \\{item_class}>")],
                );
            }
            true
        });
        changed
    }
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
}
