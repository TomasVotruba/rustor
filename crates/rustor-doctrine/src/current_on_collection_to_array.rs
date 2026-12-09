//! Turns `current()` on a Doctrine Collection into `current()` on its
//! `->toArray()`: current() of an object reads its first property, not its
//! first element.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::{CollectionTypes, function_call, new_method_call};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::objecttype;

/// Adds `->toArray()` to a Collection passed to current().
#[derive(Default)]
pub struct CurrentOnCollectionToArray {
    class_registry: Option<Arc<Registry>>,
}

impl CurrentOnCollectionToArray {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        CurrentOnCollectionToArray {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for CurrentOnCollectionToArray {
    fn name(&self) -> &'static str {
        "doctrine-current-on-collection-to-array"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut matched = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let collection_types = CollectionTypes::new(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Some((_, arguments)) = function_call(node, "current") else {
                    return;
                };
                if let [argument] = arguments.as_slice()
                    && argument
                        .expr
                        .as_ref()
                        .is_some_and(|expr| collection_types.non_null_collection(expr, scope))
                {
                    matched.insert(std::ptr::from_ref(*argument) as usize);
                }
            });
        }
        if matched.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            if let Node::Argument(argument) = node
                && matched.contains(&(std::ptr::from_ref(&**argument) as usize))
                && let Some(expr) = argument.expr.take()
            {
                argument.expr = Some(new_method_call(arena, expr, "toArray", None, None));
            }
            true
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&CurrentOnCollectionToArray::new(), source, expected);
    }

    #[test]
    fn adds_toarray_to_a_documented_collection_property() {
        check(
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class SimpleClass
{
    /**
     * @var Collection<int, string>
     */
    public $items;

    public function merge()
    {
        return current($this->items);
    }
}
"#,
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class SimpleClass
{
    /**
     * @var Collection<int, string>
     */
    public $items;

    public function merge()
    {
        return current($this->items->toArray());
    }
}
"#,
        );
    }

    #[test]
    fn adds_toarray_to_a_variable_assigned_a_collection_once() {
        check(
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class AssignedVariable
{
    public Collection $items;

    public function first()
    {
        $items = $this->items;
        return current($items);
    }
}
"#,
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class AssignedVariable
{
    public Collection $items;

    public function first()
    {
        $items = $this->items;
        return current($items->toArray());
    }
}
"#,
        );
    }

    #[test]
    fn keeps_an_array_property() {
        check(
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class SkipNonCollection
{
    /**
     * @var array<int, string>
     */
    public $items;

    public function merge()
    {
        return current($this->items);
    }
}
"#,
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class SkipNonCollection
{
    /**
     * @var array<int, string>
     */
    public $items;

    public function merge()
    {
        return current($this->items);
    }
}
"#,
        );
    }
}
