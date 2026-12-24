//! Moves off the `Criteria::ASC` and `Criteria::DESC` constants
//! doctrine/collections 2.2 deprecated.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::Node;
use php_parser::visitor::nsresolver::{resolve_names, resolved_name};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::{CRITERIA_CLASS, arguments, is_criteria, is_method, is_subtype};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect, replace};
use rustor_base::rule::internal::phpstring::decode;
use rustor_base::rule::internal::scope;
use rustor_base::rule::internal::snippet;
use rustor_base::rule::internal::types::Types;

const ORDER_CLASS: &str = "Doctrine\\Common\\Collections\\Order";

/// Turns the 'ASC'/'DESC' directions of `$criteria->orderBy([...])` and
/// `new Criteria($expr, [...])` into `\Doctrine\Common\Collections\Order::Ascending`/`Descending`,
/// and any other `Criteria::ASC`/`Criteria::DESC` into the plain 'ASC'/'DESC' string.
#[derive(Default)]
pub struct CriteriaOrderingConstantsDeprecation {
    class_registry: Option<Arc<Registry>>,
}

impl CriteriaOrderingConstantsDeprecation {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        CriteriaOrderingConstantsDeprecation {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for CriteriaOrderingConstantsDeprecation {
    fn name(&self) -> &'static str {
        "doctrine-criteria-ordering-constants-deprecation"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        // array items whose value becomes an Order case, by item address
        let mut order_cases: HashMap<usize, &'static str> = HashMap::new();
        // Criteria constant fetches that become a string, by fetch address
        let mut strings: HashMap<usize, String> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = context.object_types(tree, self.class_registry.as_deref());
            let mut in_order_by = HashSet::new();
            scope::walk(tree, &mut |node, scope| {
                let orderings = match node {
                    Node::ExprMethodCall(call) => {
                        if !is_method(call, &["orderBy"])
                            || !call.var.as_ref().is_some_and(|var| is_criteria(&resolver, var, scope))
                        {
                            return;
                        }
                        arguments(call.args.as_deref()).and_then(|arguments| arguments.first().copied())
                    }
                    Node::ExprNew(new) => {
                        let is_criteria_class = new.class.as_ref().is_some_and(|class| {
                            resolved_name(class).is_some_and(|name| {
                                is_subtype(&resolver, name.strip_prefix('\\').unwrap_or(name), CRITERIA_CLASS)
                            })
                        });
                        if !is_criteria_class {
                            return;
                        }
                        arguments(new.args.as_deref()).and_then(|arguments| arguments.get(1).copied())
                    }
                    _ => return,
                };
                let Some(Node::ExprArray(array)) = orderings.and_then(|argument| argument.expr.as_ref()) else {
                    return;
                };
                for item in array.items.iter().flatten() {
                    let Node::ExprArrayItem(item) = item else {
                        continue;
                    };
                    let Some(value) = item.val.as_ref() else {
                        continue;
                    };
                    if let Some(direction) = direction_of(value) {
                        order_cases.insert(std::ptr::from_ref(&**item) as usize, order_case(&direction));
                        inspect(value, &mut |node| {
                            if let Node::ExprClassConstFetch(fetch) = node {
                                in_order_by.insert(std::ptr::from_ref(&**fetch) as usize);
                            }
                            true
                        });
                    }
                }
            });
            inspect(tree, &mut |node| {
                if let Node::ExprClassConstFetch(fetch) = node {
                    let address = std::ptr::from_ref(&**fetch) as usize;
                    if !in_order_by.contains(&address)
                        && let Some(constant) = criteria_constant(node, &resolver)
                    {
                        strings.insert(address, constant);
                    }
                }
                true
            });
        }
        if order_cases.is_empty() && strings.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        replace(root, &mut |node| match node {
            Node::ExprArrayItem(item) => {
                if let Some(order_case) = order_cases.get(&(std::ptr::from_ref(&**item) as usize))
                    && let Some(value) = item.val.as_ref()
                    && let Some(fetch) = snippet::parse_expression(
                        arena,
                        &format!("\\Doctrine\\Common\\Collections\\Order::{order_case}"),
                    )
                {
                    item.val = Some(snippet::replacement(arena, fetch, value));
                    changed = true;
                }
                None
            }
            Node::ExprClassConstFetch(fetch) => {
                let constant = strings.get(&(std::ptr::from_ref(&**fetch) as usize))?;
                let literal = snippet::parse_expression(arena, &format!("'{constant}'"))?;
                changed = true;
                Some(snippet::replacement(arena, literal, node))
            }
            _ => None,
        });
        if changed {
            // the rules after this one read the new Order names
            resolve_names(arena, root);
        }
        changed
    }
}

fn order_case(direction: &str) -> &'static str {
    if direction == "ASC" { "Ascending" } else { "Descending" }
}

fn is_direction(text: &str) -> bool {
    text == "ASC" || text == "DESC"
}

/// An ordering direction: an 'ASC'/'DESC' string in any casing, the ASC or DESC
/// constant of any class, as Rector's check of the class always passes, or the
/// value of an Order case.
fn direction_of(value: &Node<'_>) -> Option<String> {
    match value {
        Node::ScalarString(literal) => {
            let (text, _) = decode(literal.value.unwrap_or_default())?;
            let direction = String::from_utf8_lossy(&text).to_uppercase();
            is_direction(&direction).then_some(direction)
        }
        Node::ExprClassConstFetch(fetch) => {
            if !matches!(
                fetch.class,
                Some(Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_))
            ) {
                return None;
            }
            let direction = identifier_name(fetch.r#const.as_ref())?.to_uppercase();
            is_direction(&direction).then_some(direction)
        }
        Node::ExprPropertyFetch(fetch) => {
            if identifier_name(fetch.prop.as_ref()) != Some("value") {
                return None;
            }
            let Some(Node::ExprClassConstFetch(case)) = fetch.var.as_ref() else {
                return None;
            };
            let class_name = case.class.as_ref().and_then(resolved_name)?;
            if !class_name.trim_start_matches('\\').eq_ignore_ascii_case(ORDER_CLASS) {
                return None;
            }
            match identifier_name(case.r#const.as_ref())? {
                "Ascending" => Some("ASC".to_string()),
                "Descending" => Some("DESC".to_string()),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Reads `Criteria::ASC` or `Criteria::DESC`, a Criteria subclass included.
fn criteria_constant(node: &Node<'_>, resolver: &Types<'_>) -> Option<String> {
    let Node::ExprClassConstFetch(fetch) = node else {
        return None;
    };
    let class = fetch.class.as_ref()?;
    if !matches!(
        class,
        Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_)
    ) {
        return None;
    }
    let constant = identifier_name(fetch.r#const.as_ref())?;
    if !is_direction(constant) {
        return None;
    }
    let class_name = resolved_name(class).unwrap_or_default();
    let class_name = class_name.strip_prefix('\\').unwrap_or(class_name);
    if matches!(class_name.to_lowercase().as_str(), "self" | "static" | "parent" | "") {
        return None;
    }
    resolver
        .is_subtype(class_name, CRITERIA_CLASS)
        .then(|| constant.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{assert_rule, with_root};

    fn check(source: &str, expected: &str) {
        let mut registry = Registry::new();
        with_root(source, |_, root| registry.collect(root));
        assert_rule(
            &CriteriaOrderingConstantsDeprecation::with_registry(Arc::new(registry)),
            source,
            expected,
        );
    }

    #[test]
    fn replaces_orderby_directions_with_the_order_enum() {
        check(
            r#"<?php
use Doctrine\Common\Collections\Criteria;

$criteria = new Criteria();
$criteria->orderBy(['someProperty' => 'ASC', 'anotherProperty' => 'desc', 'third' => Criteria::DESC]);"#,
            r#"<?php
use Doctrine\Common\Collections\Criteria;

$criteria = new Criteria();
$criteria->orderBy(['someProperty' => \Doctrine\Common\Collections\Order::Ascending, 'anotherProperty' => \Doctrine\Common\Collections\Order::Descending, 'third' => \Doctrine\Common\Collections\Order::Descending]);"#,
        );
    }

    #[test]
    fn replaces_the_orderings_of_a_new_criteria_and_order_case_values() {
        check(
            r#"<?php
use Doctrine\Common\Collections\Criteria;
use Doctrine\Common\Collections\Order;

$criteria = new Criteria(null, ['id' => Criteria::ASC, 'name' => 'desc', 'dateAdded' => Order::Descending->value]);
$criteria = Criteria::create()->orderBy(['dateAdded' => Order::Descending->value, 'id' => Other::ASC]);
$criteria = new Criteria(null);"#,
            r#"<?php
use Doctrine\Common\Collections\Criteria;
use Doctrine\Common\Collections\Order;

$criteria = new Criteria(null, ['id' => \Doctrine\Common\Collections\Order::Ascending, 'name' => \Doctrine\Common\Collections\Order::Descending, 'dateAdded' => \Doctrine\Common\Collections\Order::Descending]);
$criteria = Criteria::create()->orderBy(['dateAdded' => \Doctrine\Common\Collections\Order::Descending, 'id' => \Doctrine\Common\Collections\Order::Ascending]);
$criteria = new Criteria(null);"#,
        );
    }

    #[test]
    fn replaces_other_criteria_constants_with_strings() {
        check(
            r#"<?php
use Doctrine\Common\Collections\Criteria;

$query->addOrderBy('something', Criteria::ASC);"#,
            r#"<?php
use Doctrine\Common\Collections\Criteria;

$query->addOrderBy('something', 'ASC');"#,
        );
    }

    #[test]
    fn leaves_another_class_and_an_unknown_receiver_untouched() {
        check(
            r#"<?php
$query->addOrderBy('something', Other::ASC);
$unknown->orderBy(['someProperty' => 'ASC']);"#,
            r#"<?php
$query->addOrderBy('something', Other::ASC);
$unknown->orderBy(['someProperty' => 'ASC']);"#,
        );
    }
}
