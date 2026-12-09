//! Drops is_array() checks on a Doctrine Collection, which never is an array:
//! `if (is_array($items))` goes, the body of `if (!is_array($items))` stays,
//! and `is_array($items) ? $a : $b` keeps `$b` (`$a` when compared
//! `=== false`). A null Collection is no array either.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::{CollectionTypes, drops_comment, function_call, node_address};
use rustor_base::rule::internal::funccall::{adopt_leading_trivia, is_constant};
use rustor_base::rule::internal::ifunwrap::{self, Branch};
use rustor_base::rule::internal::nodewalk::replace_with_parent;
use rustor_base::rule::internal::objecttype::{self, Scope};
use rustor_base::rule::internal::precedence;

/// Removes is_array() checks on a Collection.
#[derive(Default)]
pub struct RemoveIsArrayOnCollection {
    class_registry: Option<Arc<Registry>>,
}

impl RemoveIsArrayOnCollection {
    /// Resolves Collection subtypes against project-wide data.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        RemoveIsArrayOnCollection {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for RemoveIsArrayOnCollection {
    fn name(&self) -> &'static str {
        "doctrine-remove-is-array-on-collection"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut branches = HashMap::new();
        // the ternaries to replace, by whether they keep their true branch
        let mut ternaries = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let types = CollectionTypes::new(tree, self.class_registry.as_deref());
            let is_array_on_collection = |expr: Option<&Node<'_>>, scope: &Scope<'_, 'a>| {
                let Some((_, arguments)) = expr.and_then(|expr| function_call(expr, "is_array")) else {
                    return false;
                };
                let [argument] = arguments.as_slice() else {
                    return false;
                };
                argument
                    .expr
                    .as_ref()
                    .is_some_and(|value| types.collection(value, scope).1)
            };
            objecttype::walk(tree, &mut |node, scope| match node {
                Node::StmtIf(if_node) => {
                    let branch = match if_node.cond.as_ref() {
                        Some(Node::ExprBooleanNot(not)) if is_array_on_collection(not.expr.as_ref(), scope) => {
                            Branch::Body
                        }
                        condition if is_array_on_collection(condition, scope) => Branch::Else,
                        _ => Branch::Keep,
                    };
                    if branch != Branch::Keep {
                        branches.insert(node_address(node), branch);
                    }
                }
                Node::ExprTernary(ternary) => {
                    if ternary.if_true.is_none() {
                        return;
                    }
                    let keeps_true = match ternary.cond.as_ref() {
                        Some(Node::ExprBinaryIdentical(identical))
                            if identical
                                .right
                                .as_ref()
                                .is_some_and(|right| is_constant(right, "false")) =>
                        {
                            if !is_array_on_collection(identical.left.as_ref(), scope) {
                                return;
                            }
                            true
                        }
                        condition if is_array_on_collection(condition, scope) => false,
                        _ => return,
                    };
                    let kept = if keeps_true {
                        &ternary.if_true
                    } else {
                        &ternary.if_false
                    };
                    if kept.as_ref().is_some_and(|kept| !drops_comment(node, kept)) {
                        ternaries.insert(node_address(node), keeps_true);
                    }
                }
                _ => {}
            });
        }
        if branches.is_empty() && ternaries.is_empty() {
            return false;
        }

        if !branches.is_empty() {
            ifunwrap::rewrite(context.arena, root, &mut |if_node| {
                let address = std::ptr::from_ref(&if_node.attributes) as usize;
                branches.get(&address).copied().unwrap_or_default()
            });
        }
        if ternaries.is_empty() {
            return true;
        }
        let wrapped = RefCell::new(HashSet::new());
        replace_with_parent(
            root,
            &mut |child, parent| {
                let address = node_address(child);
                let Some(&keeps_true) = ternaries.get(&address) else {
                    return false;
                };
                let Node::ExprTernary(ternary) = child else {
                    return false;
                };
                let kept = if keeps_true {
                    &ternary.if_true
                } else {
                    &ternary.if_false
                };
                if kept
                    .as_ref()
                    .is_some_and(|kept| precedence::needs_brackets(parent, precedence::level(kept)))
                {
                    wrapped.borrow_mut().insert(address);
                }
                true
            },
            &mut |child| {
                let address = node_address(child);
                let keeps_true = *ternaries.get(&address)?;
                let Node::ExprTernary(ternary) = child else {
                    return None;
                };
                let mut kept = if keeps_true {
                    ternary.if_true.take()?
                } else {
                    ternary.if_false.take()?
                };
                adopt_leading_trivia(context.arena, &mut kept, child);
                if wrapped.borrow().contains(&address) {
                    return Some(precedence::wrap(context.arena, kept));
                }
                Some(kept)
            },
        );
        true
    }
}

#[cfg(test)]
mod tests {
    use super::RemoveIsArrayOnCollection;
    use rustor_base::testing::assert_rule;

    #[test]
    fn removes_an_is_array_if() {
        assert_rule(
            &RemoveIsArrayOnCollection::default(),
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class RemoveIfIsArray
{
    public Collection $items;

    public function someMethod()
    {
        if (is_array($this->items)) {
            return 1;
        }

        return 2;
    }
}
"#,
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class RemoveIfIsArray
{
    public Collection $items;

    public function someMethod()
    {
        return 2;
    }
}
"#,
        );
    }

    #[test]
    fn keeps_the_body_of_a_negated_is_array_if() {
        assert_rule(
            &RemoveIsArrayOnCollection::default(),
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class RemoveNegatedIsArray
{
    public ?Collection $items;

    public function someMethod()
    {
        if (! is_array($this->items)) {
            $items = $this->items->toArray();
        }
    }
}
"#,
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class RemoveNegatedIsArray
{
    public ?Collection $items;

    public function someMethod()
    {
        $items = $this->items->toArray();
    }
}
"#,
        );
    }

    #[test]
    fn keeps_the_taken_ternary_branch() {
        assert_rule(
            &RemoveIsArrayOnCollection::default(),
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class RemoveTernary
{
    public Collection $items;

    public function someMethod()
    {
        $values = is_array($this->items) ? [] : ['two'];
        return is_array($this->items) === false ? $this->items->toArray() : $this->items;
    }
}
"#,
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class RemoveTernary
{
    public Collection $items;

    public function someMethod()
    {
        $values = ['two'];
        return $this->items->toArray();
    }
}
"#,
        );
    }

    #[test]
    fn keeps_is_array_on_anything_else() {
        let source = r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class SkipIsArrayOnNonCollection
{
    public $items;

    public function someMethod()
    {
        if (is_array([1, 2, 3])) {
            return 1;
        }

        return is_array($this->items) ? $this->items : [];
    }
}
"#;
        assert_rule(&RemoveIsArrayOnCollection::default(), source, source);
    }
}
