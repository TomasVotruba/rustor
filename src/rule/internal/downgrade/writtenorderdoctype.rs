//! Spells a native type as docblock text, members in the order written.

use php_parser::ast::Node;
use php_parser::visitor::nsresolver::resolved_name;

use crate::rule::internal::nodeutil::{name_text, text};

use super::typedoc::KEYWORD_TYPES;

/// Renders a native type as docblock text, members in the order written, class
/// names fully qualified: `?int` reads `int|null` and `(A&B)|C` reads
/// `(\A&\B)|\C`. None for a type whose meaning depends on the class it sits in
/// (`self`, `static`, `parent`).
pub fn written_order_doc_type(type_node: &Node<'_>) -> Option<String> {
    match type_node {
        Node::Nullable(nullable) => Some(format!("{}|null", written_order_doc_type(nullable.expr.as_ref()?)?)),
        Node::Union(union) => join_types(union.types.as_deref().unwrap_or_default(), "|"),
        Node::Intersection(intersection) => {
            let joined = join_types(intersection.types.as_deref().unwrap_or_default(), "&")?;
            if intersection.open_parenthesis_tkn.is_some() {
                return Some(format!("({joined})"));
            }
            Some(joined)
        }
        Node::Identifier(identifier) => doc_type_name(text(identifier.value), type_node),
        Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_) => {
            doc_type_name(&name_text(type_node), type_node)
        }
        _ => None,
    }
}

fn doc_type_name(name: &str, type_node: &Node<'_>) -> Option<String> {
    let lower = name.to_lowercase();
    if KEYWORD_TYPES.contains(&lower.as_str()) && lower != "static" {
        return Some(lower);
    }
    if lower == "self" || lower == "static" || lower == "parent" {
        return None;
    }
    let resolved = resolved_name(type_node)?;
    Some(format!("\\{}", resolved.strip_prefix('\\').unwrap_or(resolved)))
}

fn join_types(types: &[Node<'_>], separator: &str) -> Option<String> {
    let parts: Option<Vec<String>> = types.iter().map(written_order_doc_type).collect();
    Some(parts?.join(separator))
}
