//! Drops a `$collection ??= ...;` statement - port of Rector's
//! RemoveCoalesceAssignOnCollectionRector. As Rector does, it drops the
//! statement when the target is a Collection, null aside, and so is the
//! assigned value.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::{CollectionTypes, node_address};
use rustor_base::rule::internal::nodewalk::{remove_statements, rewrite_statements};
use rustor_base::rule::internal::objecttype;

/// Drops the coalesce assignments on Collections.
#[derive(Default)]
pub struct RemoveCoalesceAssignOnCollection {
    class_registry: Option<Arc<Registry>>,
}

impl RemoveCoalesceAssignOnCollection {
    /// Resolves Collection subtypes against project-wide data.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        RemoveCoalesceAssignOnCollection {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for RemoveCoalesceAssignOnCollection {
    fn name(&self) -> &'static str {
        "doctrine-remove-coalesce-assign-on-collection"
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
                let Some(Node::ExprAssignCoalesce(assign)) = statement.expr.as_ref() else {
                    return;
                };
                let types =
                    collection_types.get_or_insert_with(|| CollectionTypes::new(tree, self.class_registry.as_deref()));
                // the result is the left side without null, or the right side: a
                // Collection when both are
                let (Some(target), Some(value)) = (assign.var.as_ref(), assign.expr.as_ref()) else {
                    return;
                };
                if types.collection(target, scope).1 && types.collection(value, scope).1 {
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

#[cfg(test)]
mod tests {
    use super::RemoveCoalesceAssignOnCollection;
    use rustor_base::testing::assert_rule;

    #[test]
    fn drops_coalesce_assign_on_an_initialized_collection_property() {
        assert_rule(
            &RemoveCoalesceAssignOnCollection::default(),
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    public Collection $items;

    public function __construct()
    {
        $this->items = new ArrayCollection();
    }

    public function someMethod()
    {
        $this->items ??= new ArrayCollection();
        $this->run();
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    public Collection $items;

    public function __construct()
    {
        $this->items = new ArrayCollection();
    }

    public function someMethod()
    {
        $this->run();
    }
}"#,
        );
    }
}
