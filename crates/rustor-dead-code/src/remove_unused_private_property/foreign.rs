//! Finds the property fetches on an object that cannot be an instance of the
//! class, and the property types that may coerce an assigned value.

use std::collections::HashSet;

use php_parser::ast::Node;
use php_parser::visitor::nsresolver::attributes_resolved_name;

use rustor_base::rule::internal::nodeutil::node_id;
use rustor_base::rule::internal::nodewalk;
use rustor_base::rule::internal::scope;
use rustor_base::rule::internal::types::{FileTypes, Types};

/// PHP core classes, lowercased, no class extending nothing can be.
const BUILTIN_CLASSES: &[&str] = &[
    "stdclass",
    "datetime",
    "datetimeimmutable",
    "datetimezone",
    "dateinterval",
    "arrayobject",
    "arrayiterator",
    "splobjectstorage",
    "closure",
    "generator",
];

/// The property types an assignment may coerce its value to.
const SCALAR_TYPES: &[&str] = &["int", "float", "string", "bool"];

/// The addresses of the property fetches on an object typed with a built-in
/// class or, in a final class, with any other class. Only for a class that
/// extends and implements nothing.
pub(super) fn foreign_fetches(class_node: &Node<'_>) -> HashSet<usize> {
    let mut foreign = HashSet::new();
    let Node::StmtClass(class) = class_node else {
        return foreign;
    };
    if class.extends.is_some()
        || class
            .implements
            .as_ref()
            .is_some_and(|implements| !implements.is_empty())
    {
        return foreign;
    }
    let Some(class_name) = attributes_resolved_name(&class.attributes) else {
        return foreign;
    };
    let is_final = class.modifiers.iter().flatten().any(|modifier| {
        matches!(modifier, Node::Identifier(identifier)
            if rustor_base::rule::internal::nodeutil::text(identifier.value).eq_ignore_ascii_case("final"))
    });

    let resolver = Types::new(FileTypes::alone(class_node), None);
    scope::walk(class_node, &mut |node, scope| {
        let receiver = match node {
            Node::ExprPropertyFetch(fetch) => fetch.var.as_ref(),
            Node::ExprNullsafePropertyFetch(fetch) => fetch.var.as_ref(),
            _ => return,
        };
        if !scope
            .class_like
            .is_some_and(|class_like| std::ptr::eq(class_like, class_node))
        {
            return;
        }
        let Some(types) = receiver.and_then(|receiver| resolver.object_types(receiver, scope)) else {
            return;
        };
        if types.is_empty() {
            return;
        }
        for type_name in &types {
            let lower_name = type_name.strip_prefix('\\').unwrap_or(type_name).to_lowercase();
            if lower_name.eq_ignore_ascii_case(class_name) {
                return;
            }
            if !BUILTIN_CLASSES.contains(&lower_name.as_str()) && !is_final {
                return;
            }
        }
        foreign.insert(node_id(node));
    });
    foreign
}

/// Whether a property type holds a scalar type, which may change the value an
/// assignment to the property yields.
pub(super) fn may_coerce(type_node: Option<&Node<'_>>) -> bool {
    let Some(type_node) = type_node else {
        return false;
    };
    nodewalk::token_text(type_node)
        .to_lowercase()
        .split(['|', '&', '?', '(', ')'])
        .any(|member| SCALAR_TYPES.contains(&member))
}
