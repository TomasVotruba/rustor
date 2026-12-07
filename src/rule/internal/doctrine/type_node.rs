//! Reads native type nodes: the class a name resolves to and builtin names.

use php_parser::ast::Node;
use php_parser::visitor::nsresolver::resolved_name;

use crate::rule::internal::nodeutil::name_text;

/// The fully qualified name, without a leading separator, a native type name resolves to. A name a rule built in
/// this run carries no resolved name, so a fully qualified one is read from its parts.
pub fn name_of(type_node: &Node<'_>) -> Option<String> {
    match type_node {
        Node::NameFullyQualified(_) => Some(
            resolved_name(type_node)
                .map(|name| name.trim_start_matches('\\').to_string())
                .unwrap_or_else(|| name_text(type_node)),
        ),
        Node::Name(_) | Node::NameRelative(_) => {
            resolved_name(type_node).map(|name| name.trim_start_matches('\\').to_string())
        }
        _ => None,
    }
}

/// Whether a native type node is a name resolving to class_name.
pub fn is_name(type_node: Option<&Node<'_>>, class_name: &str) -> bool {
    type_node
        .and_then(name_of)
        .is_some_and(|name| name.eq_ignore_ascii_case(class_name))
}

/// Whether a native type node is `null`.
pub fn is_null_type(type_node: &Node<'_>) -> bool {
    matches!(type_node, Node::Name(_)) && name_text(type_node).eq_ignore_ascii_case("null")
}
