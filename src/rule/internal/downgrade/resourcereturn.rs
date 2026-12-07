//! Guards an instanceof check of a class a newer PHP returns where an older one
//! returned a resource.

use std::collections::HashSet;

use php_parser::ast::{Arena, Node};
use php_parser::visitor::nsresolver::resolved_name;

use crate::rule::internal::funccall::named;
use crate::rule::internal::nodewalk::{inspect, token_text};
use crate::rule::internal::sideeffect;
use crate::rule::internal::snippet::parse_expression;

use super::binaryoperation::is_binary_operation;
use super::expression::{lead_with_space, replace_with_parent, source, substitute};
use super::node_id;

/// Prefixes `$value instanceof \CurlHandle` and the like - a class a newer PHP
/// returns where an older one returned a resource - with an
/// `is_resource($value) ||` check. An instanceof inside a binary expression
/// that already calls `is_resource()` on the same value is left alone.
pub fn resource_return_to_object<'a>(arena: &'a Arena, root: &mut Node<'a>, class_names: &[&str]) {
    let mut checked = HashSet::new();
    inspect(root, &mut |node| {
        if is_binary_operation(node) {
            mark_resource_checked(node, &mut checked);
        }
        true
    });

    replace_with_parent(root, &mut |node, parent| {
        let Node::ExprInstanceOf(instance_of) = &*node else {
            return None;
        };
        if checked.contains(&node_id(node)) {
            return None;
        }
        let class_name = fully_qualified_name(instance_of.class.as_ref()?)?;
        let expr = instance_of.expr.as_ref()?;
        if !is_listed_class(&class_name, class_names) || !sideeffect::free(expr) {
            return None;
        }
        let replacement = parse_expression(arena, &format!("is_resource({}) || $instanceOf", source(expr)))?;
        checked.insert(node_id(node));
        let mut replacement = substitute(arena, replacement, node, parent);
        let boolean_or = match &mut replacement {
            Node::ExprBrackets(brackets) => brackets.expr.as_mut()?,
            other => other,
        };
        let Node::ExprBinaryBooleanOr(boolean_or) = boolean_or else {
            return None;
        };
        let right = boolean_or.right.as_mut()?;
        std::mem::swap(right, node);
        lead_with_space(arena, right);
        Some(replacement)
    });
}

/// Marks the instanceof checks of a binary expression whose value its first
/// `is_resource()` call tests too.
fn mark_resource_checked(binary: &Node<'_>, checked: &mut HashSet<usize>) {
    let mut tested_value = None;
    inspect(binary, &mut |node| {
        if tested_value.is_some() {
            return false;
        }
        if let Some(call) = named(node, "is_resource", 1) {
            if let Some(Node::Argument(argument)) = call.args.as_deref().and_then(<[Node<'_>]>::first) {
                tested_value = argument.expr.as_ref().map(token_text);
            }
            return false;
        }
        true
    });
    let Some(tested_value) = tested_value else {
        return;
    };
    inspect(binary, &mut |node| {
        if let Node::ExprInstanceOf(instance_of) = node
            && instance_of.expr.as_ref().map(token_text).as_deref() == Some(tested_value.as_str())
        {
            checked.insert(node_id(node));
        }
        true
    });
}

/// The resolved name of a class reference, which is none for `self`,
/// `static`, `parent` or a dynamic class.
fn fully_qualified_name(class: &Node<'_>) -> Option<String> {
    if !matches!(
        class,
        Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_)
    ) {
        return None;
    }
    let name = resolved_name(class)?;
    if matches!(name, "self" | "static" | "parent") {
        return None;
    }
    Some(name.to_string())
}

fn is_listed_class(resolved: &str, classes: &[&str]) -> bool {
    let resolved = resolved.strip_prefix('\\').unwrap_or(resolved);
    classes.iter().any(|class| resolved.eq_ignore_ascii_case(class))
}
