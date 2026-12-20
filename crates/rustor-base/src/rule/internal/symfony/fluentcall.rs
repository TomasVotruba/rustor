//! Types the receiver of a fluent call and drops calls from a chain.

use std::collections::HashSet;

use php_parser::ast::{Arena, Node};

use super::calltype::{is_builtin_type, is_instance_of_through_calls};
use super::instance::all_subtypes_of_any;
use crate::classsignature::Collector;
use crate::rule::internal::doctrine::node_address;
use crate::rule::internal::nodeutil::identifier_name;
use crate::rule::internal::nodewalk::{remove_statements, replace, rewrite_statements};
use crate::rule::internal::scope::Scope;
use crate::rule::internal::types::Types;

/// Like [`is_instance_of_through_calls`], also reading the declared type of a static property, `self::$client` or
/// `static::$client`.
pub fn is_receiver_instance_of<'t, 'a>(
    resolver: &Types<'_>,
    collector: Option<&Collector>,
    expr: &Node<'_>,
    scope: &Scope<'t, 'a>,
    classes: &[&str],
) -> bool {
    let Node::ExprStaticPropertyFetch(fetch) = expr else {
        return is_instance_of_through_calls(resolver, collector, expr, scope, classes);
    };
    let Some(collector) = collector else {
        return false;
    };
    let Some(owners) = fetch
        .class
        .as_ref()
        .and_then(|class| resolver.class_types(class, scope))
    else {
        return false;
    };
    let [owner] = owners.as_slice() else {
        return false;
    };
    let Some(Node::ExprVariable(variable)) = fetch.prop.as_ref() else {
        return false;
    };
    let Some(name) = identifier_name(variable.name.as_ref()) else {
        return false;
    };
    let Some(declared) = collector.property_type(owner, name.strip_prefix('$').unwrap_or(name), true) else {
        return false;
    };
    // a nullable property reads as its class, as Rector's isObjectType removes null
    let type_name = declared.text.strip_prefix('?').unwrap_or(&declared.text);
    let type_name = type_name.strip_prefix('\\').unwrap_or(type_name);
    if !declared.comparable
        || type_name.is_empty()
        || type_name.contains(['|', '&'])
        || is_builtin_type(&type_name.to_lowercase())
    {
        return false;
    }
    all_subtypes_of_any(resolver, &[type_name.to_string()], classes)
}

/// Drops each picked method call, by node address, from its chain, leaving its receiver in place:
/// `$a->picked()->next()` becomes `$a->next()`. A picked call standing alone as a statement on a variable or
/// property fetch, which then does nothing, is removed with the statement.
pub fn remove_fluent_calls<'a>(arena: &'a Arena, root: &mut Node<'a>, picked: &HashSet<usize>) {
    if picked.is_empty() {
        return;
    }
    rewrite_statements(root, &mut |statements| {
        remove_statements(arena, statements, &mut |statement| {
            let Node::StmtExpression(expression) = statement else {
                return false;
            };
            let Some(call @ Node::ExprMethodCall(typed)) = expression.expr.as_ref() else {
                return false;
            };
            picked.contains(&node_address(call))
                && matches!(
                    typed.var,
                    Some(Node::ExprVariable(_) | Node::ExprPropertyFetch(_) | Node::ExprStaticPropertyFetch(_))
                )
        });
    });
    replace(root, &mut |node| {
        if !picked.contains(&node_address(node)) {
            return None;
        }
        let Node::ExprMethodCall(call) = node else {
            return None;
        };
        let mut receiver = call.var.take()?;
        loop {
            if !picked.contains(&node_address(&receiver)) {
                return Some(receiver);
            }
            let Node::ExprMethodCall(inner) = receiver else {
                return Some(receiver);
            };
            let Some(next) = inner.var.take() else {
                return Some(Node::ExprMethodCall(inner));
            };
            receiver = next;
        }
    });
}
