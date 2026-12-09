//! Drops a null check guarding a Doctrine Collection in an if condition:
//! `$items === null || $x` and `$items !== null && $x` keep `$x`. The value must
//! be proven a Collection that is never null.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::{CollectionTypes, drops_comment, node_address};
use rustor_base::rule::internal::funccall::{adopt_leading_trivia, is_constant};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::objecttype;

/// Removes the null check of a Collection from an if condition.
#[derive(Default)]
pub struct RemoveIfCollectionIdenticalToNull {
    class_registry: Option<Arc<Registry>>,
}

impl RemoveIfCollectionIdenticalToNull {
    /// Resolves Collection subtypes against project-wide data.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        RemoveIfCollectionIdenticalToNull {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for RemoveIfCollectionIdenticalToNull {
    fn name(&self) -> &'static str {
        "doctrine-remove-if-collection-identical-to-null"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let types = CollectionTypes::new(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Node::StmtIf(if_node) = node else {
                    return;
                };
                let Some(condition) = if_node.cond.as_ref() else {
                    return;
                };
                let Some((null_check, kept)) = null_check(condition) else {
                    return;
                };
                if types.non_null_collection(null_check, scope) && !drops_comment(condition, kept) {
                    changed.insert(node_address(node));
                }
            });
        }
        if changed.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            if changed.contains(&node_address(node))
                && let Node::StmtIf(if_node) = node
                && let Some(mut condition) = if_node.cond.take()
            {
                let kept = match &mut condition {
                    Node::ExprBinaryBooleanOr(or) => or.right.take(),
                    Node::ExprBinaryBooleanAnd(and) => and.right.take(),
                    _ => None,
                };
                match kept {
                    Some(mut kept) => {
                        adopt_leading_trivia(context.arena, &mut kept, &condition);
                        if_node.cond = Some(kept);
                    }
                    None => if_node.cond = Some(condition),
                }
            }
            true
        });
        true
    }
}

/// The checked value and the kept operand of `$x === null || ...` or
/// `$x !== null && ...`.
fn null_check<'t, 'a>(condition: &'t Node<'a>) -> Option<(&'t Node<'a>, &'t Node<'a>)> {
    let (left, kept) = match condition {
        Node::ExprBinaryBooleanOr(or) => {
            let Some(Node::ExprBinaryIdentical(identical)) = or.left.as_ref() else {
                return None;
            };
            if !identical.right.as_ref().is_some_and(|right| is_constant(right, "null")) {
                return None;
            }
            (identical.left.as_ref()?, or.right.as_ref()?)
        }
        Node::ExprBinaryBooleanAnd(and) => {
            let Some(Node::ExprBinaryNotIdentical(not_identical)) = and.left.as_ref() else {
                return None;
            };
            if !not_identical
                .right
                .as_ref()
                .is_some_and(|right| is_constant(right, "null"))
            {
                return None;
            }
            (not_identical.left.as_ref()?, and.right.as_ref()?)
        }
        _ => return None,
    };
    Some((left, kept))
}

#[cfg(test)]
mod tests {
    use super::RemoveIfCollectionIdenticalToNull;
    use rustor_base::testing::assert_rule;

    #[test]
    fn drops_identical_null_from_or() {
        assert_rule(
            &RemoveIfCollectionIdenticalToNull::default(),
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class SomeIf
{
    public Collection $items;

    public function someMethod()
    {
        if ($this->items === null || $this->items->isEmpty()) {
            return true;
        }

        return false;
    }
}
"#,
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class SomeIf
{
    public Collection $items;

    public function someMethod()
    {
        if ($this->items->isEmpty()) {
            return true;
        }

        return false;
    }
}
"#,
        );
    }

    #[test]
    fn drops_not_identical_null_from_and() {
        assert_rule(
            &RemoveIfCollectionIdenticalToNull::default(),
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class NotIdenticalNull
{
    public Collection $items;

    public function someMethod()
    {
        if ($this->items !== null && $this->items->isEmpty()) {
            return true;
        }

        return false;
    }
}
"#,
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class NotIdenticalNull
{
    public Collection $items;

    public function someMethod()
    {
        if ($this->items->isEmpty()) {
            return true;
        }

        return false;
    }
}
"#,
        );
    }

    #[test]
    fn keeps_identical_null_in_and_and_a_nullable_collection() {
        let source = r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class SkipAnd
{
    public Collection $items;

    public ?Collection $maybe;

    public function someMethod()
    {
        if ($this->items === null && $this->items->isEmpty()) {
            return true;
        }
        if ($this->maybe === null || $this->maybe->isEmpty()) {
            return true;
        }

        return false;
    }
}
"#;
        assert_rule(&RemoveIfCollectionIdenticalToNull::default(), source, source);
    }
}
