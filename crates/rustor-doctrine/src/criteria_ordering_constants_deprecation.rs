//! Moves off the `Criteria::ASC` and `Criteria::DESC` constants
//! doctrine/collections 2.2 deprecated.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::Node;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::{CRITERIA_CLASS, arguments, is_instance, is_method};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect, replace};
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::phpstring::decode;
use rustor_base::rule::internal::snippet;

/// Turns the 'ASC'/'DESC' directions of `$criteria->orderBy([...])` into
/// `\Doctrine\Common\Collections\Order::Ascending`/`Descending`, and any other
/// `Criteria::ASC`/`Criteria::DESC` into the plain 'ASC'/'DESC' string.
///
/// The orderBy() receiver must be proven a Criteria. Unlike Rector, a direction
/// written as a constant of a class other than Criteria is left alone.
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
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            let mut in_order_by = HashSet::new();
            objecttype::walk(tree, &mut |node, scope| {
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                if !is_method(call, &["orderBy"]) {
                    return;
                }
                let Some(arguments) = arguments(call.args.as_deref()) else {
                    return;
                };
                let Some(first) = arguments.first() else {
                    return;
                };
                if first.name.is_some() || first.variadic_tkn.is_some() {
                    return;
                }
                let Some(Node::ExprArray(array)) = first.expr.as_ref() else {
                    return;
                };
                if !call
                    .var
                    .as_ref()
                    .is_some_and(|var| is_instance(&resolver, var, scope, CRITERIA_CLASS))
                {
                    return;
                }
                for item in array.items.iter().flatten() {
                    let Node::ExprArrayItem(item) = item else {
                        continue;
                    };
                    let Some(value) = item.val.as_ref() else {
                        continue;
                    };
                    if let Some(direction) = direction_of(value, &resolver) {
                        order_cases.insert(std::ptr::from_ref(&**item) as usize, order_case(&direction));
                        if let Node::ExprClassConstFetch(fetch) = value {
                            in_order_by.insert(std::ptr::from_ref(&**fetch) as usize);
                        }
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
        changed
    }
}

fn order_case(direction: &str) -> &'static str {
    if direction == "ASC" { "Ascending" } else { "Descending" }
}

fn is_direction(text: &str) -> bool {
    text == "ASC" || text == "DESC"
}

/// An orderBy() direction: an 'ASC'/'DESC' string in any casing, or a Criteria
/// constant.
fn direction_of(value: &Node<'_>, resolver: &Resolver<'_, '_, '_>) -> Option<String> {
    match value {
        Node::ScalarString(literal) => {
            let (text, _) = decode(literal.value.unwrap_or_default())?;
            let direction = String::from_utf8_lossy(&text).to_uppercase();
            is_direction(&direction).then_some(direction)
        }
        Node::ExprClassConstFetch(_) => criteria_constant(value, resolver),
        _ => None,
    }
}

/// Reads `Criteria::ASC` or `Criteria::DESC`, a Criteria subclass included.
fn criteria_constant(node: &Node<'_>, resolver: &Resolver<'_, '_, '_>) -> Option<String> {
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
