//! Spells a Criteria ordering with PHP's SortDirection enum instead of the
//! Order enum doctrine/collections 3.1 deprecated.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::Node;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::{
    CRITERIA_CLASS, arguments, is_criteria, is_instance, is_method, sort_direction_fetch,
};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::objecttype::{self, Resolver};

const ORDER_CLASS: &str = "Doctrine\\Common\\Collections\\Order";

/// Turns `Order::Ascending` (or `Order::Ascending->value`) in the orderings of
/// `$criteria->orderBy([...])` and `new Criteria($expr, [...])` into
/// `\SortDirection::Ascending`, likewise Descending.
#[derive(Default)]
pub struct CriteriaOrderToSortDirection {
    class_registry: Option<Arc<Registry>>,
}

impl CriteriaOrderToSortDirection {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        CriteriaOrderToSortDirection {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for CriteriaOrderToSortDirection {
    fn name(&self) -> &'static str {
        "doctrine-criteria-order-to-sort-direction"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        // array items whose value becomes a SortDirection case, by item address
        let mut order_cases: HashMap<usize, &'static str> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let (argument_nodes, position) = match node {
                    Node::ExprMethodCall(call) => {
                        if !is_method(call, &["orderBy"])
                            || !call.var.as_ref().is_some_and(|var| is_criteria(&resolver, var, scope))
                        {
                            return;
                        }
                        (call.args.as_deref(), 0)
                    }
                    Node::ExprNew(new) => {
                        if !is_instance(&resolver, node, scope, CRITERIA_CLASS) {
                            return;
                        }
                        (new.args.as_deref(), 1)
                    }
                    _ => return,
                };
                let Some(arguments) = arguments(argument_nodes) else {
                    return;
                };
                let Some(Node::ExprArray(array)) = arguments.get(position).and_then(|argument| argument.expr.as_ref())
                else {
                    return;
                };
                for item in array.items.iter().flatten() {
                    if let Node::ExprArrayItem(item) = item
                        && let Some(order_case) = item.val.as_ref().and_then(order_case_of)
                    {
                        order_cases.insert(std::ptr::from_ref(&**item) as usize, order_case);
                    }
                }
            });
        }
        if order_cases.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            if let Node::ExprArrayItem(item) = node
                && let Some(order_case) = order_cases.get(&(std::ptr::from_ref(&**item) as usize))
                && let Some(value) = item.val.as_ref()
                && let Some(fetch) = sort_direction_fetch(arena, order_case, value)
            {
                item.val = Some(fetch);
            }
            true
        });
        true
    }
}

/// Reads `Order::Ascending`/`Order::Descending`, optionally followed by
/// `->value`.
fn order_case_of(value: &Node<'_>) -> Option<&'static str> {
    let mut value = value;
    if let Node::ExprPropertyFetch(fetch) = value
        && identifier_name(fetch.prop.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("value"))
    {
        value = fetch.var.as_ref()?;
    }
    let Node::ExprClassConstFetch(fetch) = value else {
        return None;
    };
    let class_name = fetch.class.as_ref().and_then(resolved_name).unwrap_or_default();
    if !class_name
        .strip_prefix('\\')
        .unwrap_or(class_name)
        .eq_ignore_ascii_case(ORDER_CLASS)
    {
        return None;
    }
    match identifier_name(fetch.r#const.as_ref())? {
        "Ascending" => Some("Ascending"),
        "Descending" => Some("Descending"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{assert_rule, with_root};

    fn check(source: &str, expected: &str) {
        let mut registry = Registry::new();
        with_root(source, |_, root| registry.collect(root));
        assert_rule(
            &CriteriaOrderToSortDirection::with_registry(Arc::new(registry)),
            source,
            expected,
        );
    }

    #[test]
    fn replaces_order_cases_with_sortdirection() {
        check(
            r#"<?php
use Doctrine\Common\Collections\Criteria;
use Doctrine\Common\Collections\Order;

function run(Criteria $criteria)
{
    $criteria->orderBy(['name' => Order::Ascending, 'id' => 'ASC']);
    Criteria::create()->orderBy(['date' => Order::Descending->value]);
    return new Criteria(null, ['name' => \Doctrine\Common\Collections\Order::Descending]);
}"#,
            r#"<?php
use Doctrine\Common\Collections\Criteria;
use Doctrine\Common\Collections\Order;

function run(Criteria $criteria)
{
    $criteria->orderBy(['name' => \SortDirection::Ascending, 'id' => 'ASC']);
    Criteria::create()->orderBy(['date' => \SortDirection::Descending]);
    return new Criteria(null, ['name' => \SortDirection::Descending]);
}"#,
        );
    }

    #[test]
    fn skips_another_receiver_and_order_outside_an_ordering() {
        check(
            r#"<?php
use Doctrine\Common\Collections\Criteria;
use Doctrine\Common\Collections\Order;

function run(Criteria $criteria, Order $order, $sorter): bool
{
    $sorter->orderBy(['name' => Order::Ascending]);
    $criteria->orderBy(['name' => $order]);
    return $order === Order::Ascending;
}"#,
            r#"<?php
use Doctrine\Common\Collections\Criteria;
use Doctrine\Common\Collections\Order;

function run(Criteria $criteria, Order $order, $sorter): bool
{
    $sorter->orderBy(['name' => Order::Ascending]);
    $criteria->orderBy(['name' => $order]);
    return $order === Order::Ascending;
}"#,
        );
    }
}
