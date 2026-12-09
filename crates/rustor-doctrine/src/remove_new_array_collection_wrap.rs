//! Drops `new ArrayCollection($items)` around a value proven a Doctrine
//! Collection already, keeping `$items`.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::Node;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::positional_arguments;
use rustor_base::rule::internal::doctrine::{ARRAY_COLLECTION_CLASS, CollectionTypes, drops_comment, node_address};
use rustor_base::rule::internal::funccall::adopt_leading_trivia;
use rustor_base::rule::internal::nodewalk::replace;
use rustor_base::rule::internal::objecttype;

/// Unwraps a Collection passed to new ArrayCollection().
#[derive(Default)]
pub struct RemoveNewArrayCollectionWrap {
    class_registry: Option<Arc<Registry>>,
}

impl RemoveNewArrayCollectionWrap {
    /// Resolves Collection subtypes against project-wide data.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        RemoveNewArrayCollectionWrap {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for RemoveNewArrayCollectionWrap {
    fn name(&self) -> &'static str {
        "doctrine-remove-new-array-collection-wrap"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut unwrapped = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let types = CollectionTypes::new(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Node::ExprNew(new) = node else {
                    return;
                };
                let class_name = new.class.as_ref().and_then(resolved_name).unwrap_or_default();
                if !class_name
                    .strip_prefix('\\')
                    .unwrap_or(class_name)
                    .eq_ignore_ascii_case(ARRAY_COLLECTION_CLASS)
                {
                    return;
                }
                let Some(arguments) = positional_arguments(new.args.as_deref().unwrap_or_default()) else {
                    return;
                };
                let [argument] = arguments.as_slice() else {
                    return;
                };
                let Some(kept) = argument.expr.as_ref() else {
                    return;
                };
                if !drops_comment(node, kept) && types.collection(kept, scope).1 {
                    unwrapped.insert(node_address(node));
                }
            });
        }
        if unwrapped.is_empty() {
            return false;
        }
        let mut changed = false;
        replace(root, &mut |node| {
            if !unwrapped.contains(&node_address(node)) {
                return None;
            }
            let Node::ExprNew(new) = node else {
                return None;
            };
            let Some(Node::Argument(argument)) = new.args.as_mut()?.first_mut() else {
                return None;
            };
            let mut kept = argument.expr.take()?;
            adopt_leading_trivia(context.arena, &mut kept, node);
            changed = true;
            Some(kept)
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::RemoveNewArrayCollectionWrap;
    use rustor_base::testing::assert_rule;

    #[test]
    fn unwraps_a_collection() {
        assert_rule(
            &RemoveNewArrayCollectionWrap::default(),
            r#"<?php
namespace App;

use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;

final class RedundantWrap
{
    public Collection $items;

    public ?Collection $maybe;

    public function someMethod()
    {
        $values = new ArrayCollection($this->items);
        $more = new ArrayCollection($this->maybe);
    }
}
"#,
            r#"<?php
namespace App;

use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;

final class RedundantWrap
{
    public Collection $items;

    public ?Collection $maybe;

    public function someMethod()
    {
        $values = $this->items;
        $more = $this->maybe;
    }
}
"#,
        );
    }

    #[test]
    fn keeps_an_empty_or_array_wrap() {
        let source = r#"<?php
namespace App;

use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;

final class SkipEmptyCollection
{
    public Collection $items;

    public function someMethod(array $items)
    {
        $values = new ArrayCollection();
        $more = new ArrayCollection($items);
    }
}
"#;
        assert_rule(&RemoveNewArrayCollectionWrap::default(), source, source);
    }
}
