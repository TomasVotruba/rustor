//! Turns `in_array($item, $collection)` on a Doctrine Collection into
//! `$collection->contains($item)`. in_array() takes arrays only; contains()
//! compares strictly, so a non-strict third argument keeps the call.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Node, Vec as ArenaVec};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::{CollectionTypes, function_call, new_method_call};
use rustor_base::rule::internal::funccall::{adopt_leading_trivia, is_constant};
use rustor_base::rule::internal::nodewalk::{comment_text, leading_token, replace, set_leading_trivia, token_comments};
use rustor_base::rule::internal::objecttype;

/// Replaces in_array() on a Collection with contains().
#[derive(Default)]
pub struct InArrayOnCollectionToContainsCall {
    class_registry: Option<Arc<Registry>>,
}

impl InArrayOnCollectionToContainsCall {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        InArrayOnCollectionToContainsCall {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for InArrayOnCollectionToContainsCall {
    fn name(&self) -> &'static str {
        "doctrine-in-array-on-collection-to-contains-call"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut matched = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let collection_types = CollectionTypes::new(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Some((call, arguments)) = function_call(node, "in_array") else {
                    return;
                };
                if !(2..=3).contains(&arguments.len()) {
                    return;
                }
                if arguments
                    .get(2)
                    .is_some_and(|strict| !strict.expr.as_ref().is_some_and(|expr| is_constant(expr, "true")))
                {
                    return;
                }
                if comment_text(node) != token_comments(leading_token(node)) {
                    return;
                }
                if arguments[1]
                    .expr
                    .as_ref()
                    .is_some_and(|haystack| collection_types.non_null_collection(haystack, scope))
                {
                    matched.insert(std::ptr::from_ref(call) as usize);
                }
            });
        }
        if matched.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        replace(root, &mut |node| {
            let Node::ExprFunctionCall(call) = node else {
                return None;
            };
            if !matched.contains(&(std::ptr::from_ref(&**call) as usize)) {
                return None;
            }
            changed = true;
            let mut arguments = call.args.take()?;
            let mut receiver = match arguments.get_mut(1) {
                Some(Node::Argument(haystack)) => haystack.expr.take()?,
                _ => return None,
            };
            adopt_leading_trivia(arena, &mut receiver, node);
            let mut needle = arguments.into_iter().next()?;
            set_leading_trivia(arena, &mut needle, None);
            let mut contained = ArenaVec::new_in(arena);
            contained.push(needle);
            Some(new_method_call(arena, receiver, "contains", Some(contained), None))
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&InArrayOnCollectionToContainsCall::new(), source, expected);
    }

    #[test]
    fn turns_in_array_into_contains() {
        check(
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class InArrayCollection
{
    public Collection $items;

    public function has()
    {
        return in_array(1, $this->items);
    }
}
"#,
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class InArrayCollection
{
    public Collection $items;

    public function has()
    {
        return $this->items->contains(1);
    }
}
"#,
        );
    }

    #[test]
    fn turns_a_strict_in_array_into_contains() {
        check(
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

function has(Collection $items, $item)
{
    return in_array($item, $items, true);
}
"#,
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

function has(Collection $items, $item)
{
    return $items->contains($item);
}
"#,
        );
    }

    #[test]
    fn keeps_a_non_strict_third_argument_and_an_unknown_haystack() {
        check(
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

function has(Collection $items, $other, $item)
{
    return in_array($item, $items, false) || in_array($item, $other);
}
"#,
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

function has(Collection $items, $other, $item)
{
    return in_array($item, $items, false) || in_array($item, $other);
}
"#,
        );
    }
}
