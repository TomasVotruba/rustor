//! Adds `->toArray()` to a Collection passed to array_merge(), which takes arrays only.

use std::sync::Arc;

use php_parser::ast::{Argument, ExprVariable, IntoNode, Node};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::{CollectionTypes, function_call, new_method_call};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::scope::walk;

/// Turns the never-null Collection arguments of array_merge() into arrays.
#[derive(Default)]
pub struct ArrayMergeOnCollectionToArray {
    class_registry: Option<Arc<Registry>>,
}

impl ArrayMergeOnCollectionToArray {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves Collection subtypes against project-wide data.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        ArrayMergeOnCollectionToArray {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for ArrayMergeOnCollectionToArray {
    fn name(&self) -> &'static str {
        "doctrine-array-merge-on-collection-to-array"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut arguments = Vec::new();
        {
            let collection_types = CollectionTypes::new(context, root, self.class_registry.as_deref());
            walk(root, &mut |node, scope| {
                let Some((_, call_arguments)) = function_call(node, "array_merge") else {
                    return;
                };
                for argument in call_arguments {
                    if argument
                        .expr
                        .as_ref()
                        .is_some_and(|expr| collection_types.non_null_collection(expr, scope))
                    {
                        arguments.push(argument as *const Argument<'_> as usize);
                    }
                }
            });
        }
        if arguments.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            if let Node::Argument(argument) = node
                && arguments.contains(&(&**argument as *const Argument<'_> as usize))
                && let Some(expr) = argument.expr.as_mut()
            {
                let collection = std::mem::replace(expr, ExprVariable::default().node(arena));
                *expr = new_method_call(arena, collection, "toArray", None, None);
            }
            true
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::ArrayMergeOnCollectionToArray;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&ArrayMergeOnCollectionToArray::new(), source, expected);
    }

    #[test]
    fn adds_toarray_to_a_documented_collection_property() {
        check(
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class SetFirstParameterArray
{
    /**
     * @var Collection<int, string>
     */
    public $items;

    public function merge()
    {
        return array_merge([], $this->items);
    }
}
"#,
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class SetFirstParameterArray
{
    /**
     * @var Collection<int, string>
     */
    public $items;

    public function merge()
    {
        return array_merge([], $this->items->toArray());
    }
}
"#,
        );
    }

    #[test]
    fn adds_toarray_to_a_typed_parameter() {
        check(
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

function merge(Collection $items, array $more)
{
    return array_merge($items, $more);
}
"#,
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

function merge(Collection $items, array $more)
{
    return array_merge($items->toArray(), $more);
}
"#,
        );
    }

    #[test]
    fn keeps_an_array_and_a_nullable_collection() {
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

    public ?Collection $maybe;

    public function merge()
    {
        return array_merge($this->items, $this->maybe);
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

    public ?Collection $maybe;

    public function merge()
    {
        return array_merge($this->items, $this->maybe);
    }
}
"#,
        );
    }
}
