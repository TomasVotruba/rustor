//! Resolves the classes an expression may be an instance of, reaching on through method return types and `@var`
//! typed properties.

use php_parser::ast::{ExprMethodCall, ExprPropertyFetch, Node};

use super::instance::all_subtypes_of_any;
use crate::classsignature::Collector;
use crate::rule::internal::localcallee::is_this;
use crate::rule::internal::nodeutil::identifier_name;
use crate::rule::internal::objecttype::{Resolver, Scope};

/// Like [`Resolver::object_types`], reaching on to a method call whose receiver is one known class (or the trait it
/// uses) declaring the method's return type as one class, `self` or `static`, natively or by `@return`, and to a
/// property typed by `@var`. The collector renders `self` (and the all but unused `parent`) as an empty,
/// incomparable type, read here as the receiver.
pub fn object_types<'t, 'a>(
    resolver: &Resolver<'t, 'a, '_>,
    collector: Option<&Collector>,
    expr: &Node<'_>,
    scope: &Scope<'t, 'a>,
) -> Option<Vec<String>> {
    object_types_dropping_null(resolver, collector, expr, scope, false)
}

/// Like [`object_types`]; with drop_null a docblock type of a class or null reads as the class, as Rector's
/// isObjectType removes null.
fn object_types_dropping_null<'t, 'a>(
    resolver: &Resolver<'t, 'a, '_>,
    collector: Option<&Collector>,
    expr: &Node<'_>,
    scope: &Scope<'t, 'a>,
    drop_null: bool,
) -> Option<Vec<String>> {
    let Some(collector) = collector else {
        return resolver.object_types(expr, scope);
    };
    match expr {
        Node::ExprPropertyFetch(fetch) => resolver
            .object_types(expr, scope)
            .or_else(|| property_doc_types(collector, fetch, scope, drop_null)),
        Node::ExprMethodCall(call) => call_types(resolver, collector, call, scope, drop_null),
        _ => resolver.object_types(expr, scope),
    }
}

fn call_types<'t, 'a>(
    resolver: &Resolver<'t, 'a, '_>,
    collector: &Collector,
    call: &ExprMethodCall<'_>,
    scope: &Scope<'t, 'a>,
    drop_null: bool,
) -> Option<Vec<String>> {
    let method_name = identifier_name(call.method.as_ref())?;
    // a call on a nullable receiver is typed by the class's method, as PHPStan does
    let receivers = object_types_dropping_null(resolver, Some(collector), call.var.as_ref()?, scope, true)?;
    let [receiver] = receivers.as_slice() else {
        return None;
    };
    let method = collector
        .trait_method(receiver, method_name)
        .or_else(|| collector.method(receiver, method_name))?;
    let return_type = method.return_type.text.as_str();
    if return_type == "static" || (return_type.is_empty() && !method.return_type.comparable) {
        return Some(receivers);
    }
    if return_type.is_empty() && !method.doc_return_type.is_empty() {
        return doc_classes(&method.doc_return_type, drop_null);
    }
    if return_type.is_empty()
        || return_type.contains(['?', '|', '&'])
        || (!return_type.contains('\\') && is_builtin_type(return_type))
    {
        return None;
    }
    Some(vec![return_type.strip_prefix('\\').unwrap_or(return_type).to_string()])
}

/// The `@var` classes of a `$this->property` fetch.
fn property_doc_types(
    collector: &Collector,
    fetch: &ExprPropertyFetch<'_>,
    scope: &Scope<'_, '_>,
    drop_null: bool,
) -> Option<Vec<String>> {
    if !is_this(fetch.var.as_ref()) || scope.class_name.is_empty() {
        return None;
    }
    let property = identifier_name(fetch.prop.as_ref())?;
    doc_classes(collector.property_doc_type(&scope.class_name, property)?, drop_null)
}

/// Reads a resolved docblock type made only of classes, and null when drop_null allows it.
fn doc_classes(doc_type: &str, drop_null: bool) -> Option<Vec<String>> {
    let mut names = Vec::new();
    for member in doc_type.split('|') {
        if member == "null" && drop_null {
            continue;
        }
        if is_builtin_type(member) || is_doc_keyword(member) {
            return None;
        }
        names.push(member.to_string());
    }
    (!names.is_empty()).then_some(names)
}

pub(super) fn is_builtin_type(name: &str) -> bool {
    matches!(
        name,
        "array"
            | "bool"
            | "callable"
            | "false"
            | "float"
            | "int"
            | "iterable"
            | "mixed"
            | "never"
            | "null"
            | "object"
            | "string"
            | "true"
            | "void"
            | "parent"
    )
}

/// Whether the name is a docblock type keyword [`is_builtin_type`] does not cover.
fn is_doc_keyword(name: &str) -> bool {
    matches!(name, "self" | "static" | "resource" | "boolean" | "integer" | "double")
}

/// Like [`super::is_instance_of`], reaching on through method call return types, as [`object_types`] does.
pub fn is_instance_of_through_calls<'t, 'a>(
    resolver: &Resolver<'t, 'a, '_>,
    collector: Option<&Collector>,
    expr: &Node<'_>,
    scope: &Scope<'t, 'a>,
    classes: &[&str],
) -> bool {
    object_types_dropping_null(resolver, collector, expr, scope, true)
        .is_some_and(|names| all_subtypes_of_any(resolver, &names, classes))
}
