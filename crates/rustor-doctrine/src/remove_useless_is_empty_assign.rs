//! Removes `if ($items->isEmpty()) { $items = new ArrayCollection(); }` on a Collection that is never null, as it
//! only refills an empty Collection with an empty one.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{ExprAssign, Node};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::{ARRAY_COLLECTION_CLASS, CollectionTypes, is_name, node_address};
use rustor_base::rule::internal::ifunwrap::{self, Branch};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::token_text;
use rustor_base::rule::internal::objecttype;

/// Removes an if that refills an empty Collection with an empty one.
#[derive(Default)]
pub struct RemoveUselessIsEmptyAssign {
    registry: Option<Arc<Registry>>,
}

impl RemoveUselessIsEmptyAssign {
    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(registry: Arc<Registry>) -> Self {
        RemoveUselessIsEmptyAssign {
            registry: Some(registry),
        }
    }
}

impl Rule for RemoveUselessIsEmptyAssign {
    fn name(&self) -> &'static str {
        "doctrine-remove-useless-is-empty-assign"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut removed = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let collection_types = CollectionTypes::new(tree, self.registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Node::StmtIf(if_node) = node else {
                    return;
                };
                if if_node.else_if.as_ref().is_some_and(|else_ifs| !else_ifs.is_empty()) || if_node.r#else.is_some() {
                    return;
                }
                let Some(Node::ExprMethodCall(call)) = if_node.cond.as_ref() else {
                    return;
                };
                if call.args.as_ref().is_some_and(|arguments| !arguments.is_empty())
                    || !identifier_name(call.method.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("isEmpty"))
                {
                    return;
                }
                let Some(receiver) = call.var.as_ref() else {
                    return;
                };
                if !collection_types.non_null_collection(receiver, scope) {
                    return;
                }
                let Some(assign) = if_node.stmt.as_ref().and_then(sole_assign) else {
                    return;
                };
                if assign.var.as_ref().is_some_and(|target| same_target(target, receiver))
                    && assign.expr.as_ref().is_some_and(is_empty_array_collection)
                {
                    removed.insert(node_address(node));
                }
            });
        }
        if removed.is_empty() {
            return false;
        }
        ifunwrap::rewrite(context.arena, root, &mut |if_node| {
            if removed.contains(&(std::ptr::from_ref(&if_node.attributes) as usize)) {
                Branch::Else
            } else {
                Branch::Keep
            }
        });
        true
    }
}

fn sole_assign<'t, 'a>(body: &'t Node<'a>) -> Option<&'t ExprAssign<'a>> {
    let statement = match body {
        Node::StmtStmtList(block) => match block.stmts.as_deref() {
            Some([statement]) => statement,
            _ => return None,
        },
        _ => body,
    };
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    match expression.expr.as_ref() {
        Some(Node::ExprAssign(assign)) => Some(assign),
        _ => None,
    }
}

/// Whether a variable or `$this->property` is written the same way.
fn same_target(left: &Node<'_>, right: &Node<'_>) -> bool {
    matches!(left, Node::ExprVariable(_) | Node::ExprPropertyFetch(_)) && token_text(left) == token_text(right)
}

fn is_empty_array_collection(expr: &Node<'_>) -> bool {
    let Node::ExprNew(new) = expr else {
        return false;
    };
    if !is_name(new.class.as_ref(), ARRAY_COLLECTION_CLASS) {
        return false;
    }
    match new.args.as_deref().unwrap_or_default() {
        [] => true,
        [Node::Argument(argument)] => {
            argument.name.is_none()
                && argument.variadic_tkn.is_none()
                && matches!(argument.expr.as_ref(), Some(Node::ExprArray(array))
                    if array.items.as_ref().is_none_or(|items| items.is_empty()))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::RemoveUselessIsEmptyAssign;
    use rustor_base::testing::assert_rule;

    fn assert_applies(source: &str, expected: &str) {
        assert_rule(&RemoveUselessIsEmptyAssign::default(), source, expected);
    }

    #[test]
    fn removes_refilling_an_empty_collection() {
        assert_applies(
            r#"<?php
namespace App;

use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;

final class RemoveUseless
{
    public Collection $items;

    public function someMethod()
    {
        if ($this->items->isEmpty()) {
            $this->items = new ArrayCollection();
        }

        return $this->items;
    }
}
"#,
            r#"<?php
namespace App;

use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;

final class RemoveUseless
{
    public Collection $items;

    public function someMethod()
    {
        return $this->items;
    }
}
"#,
        );
    }

    #[test]
    fn keeps_another_target_another_class_and_a_filled_collection() {
        let source = r#"<?php
namespace App;

use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;

final class SkipDifferent
{
    public Collection $items;

    public function someMethod()
    {
        if ($this->items->isEmpty()) {
            $this->another = new ArrayCollection();
        }
        if ($this->items->isEmpty()) {
            $this->items = new \stdClass();
        }
        if ($this->items->isEmpty()) {
            $this->items = new ArrayCollection([1]);
        }

        return $this->items;
    }
}
"#;
        assert_applies(source, source);
    }
}
