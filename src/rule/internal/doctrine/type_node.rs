//! Reads native type nodes: the class a name resolves to and builtin names.

use php_parser::ast::{Arena, IntoNode, Node, Union, Vec as ArenaVec};
use php_parser::visitor::nsresolver::resolved_name;

use crate::rule::internal::nodeutil::{identifier_name, name_text};
use crate::rule::internal::nodewalk::clone;
use crate::rule::internal::snippet;
use crate::rule::internal::tokens;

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

/// Drops the union members keep rejects, returning the sole member left or a
/// new union of the kept ones; none when nothing was dropped or nothing is left.
pub fn keep_union_members<'a>(
    arena: &'a Arena,
    union: &Union<'a>,
    keep: &mut dyn FnMut(&Node<'a>) -> bool,
) -> Option<Node<'a>> {
    let members = union.types.as_deref().unwrap_or_default();
    let kept: std::vec::Vec<usize> = (0..members.len()).filter(|&index| keep(&members[index])).collect();
    if kept.len() == members.len() || kept.is_empty() {
        return None;
    }
    let mut nodes: std::vec::Vec<Node<'a>> = kept.iter().map(|&index| clone(arena, &members[index])).collect();
    if kept[0] != 0 {
        let first = nodes.remove(0);
        nodes.insert(0, snippet::replacement(arena, first, &members[0]));
    }
    if nodes.len() == 1 {
        return nodes.pop();
    }
    let mut types = ArenaVec::new_in(arena);
    let mut separators = ArenaVec::new_in(arena);
    for (index, node) in nodes.into_iter().enumerate() {
        if index > 0 {
            separators.push(tokens::char_token(arena, b'|'));
        }
        types.push(node);
    }
    Some(
        Union {
            types: Some(types),
            separator_tkns: Some(separators),
            ..Default::default()
        }
        .node(arena),
    )
}

/// Whether a native type node is the builtin name, such as `array`.
pub fn is_identifier_type(type_node: &Node<'_>, name: &str) -> bool {
    match type_node {
        Node::Identifier(_) => {
            identifier_name(Some(type_node)).is_some_and(|identifier| identifier.eq_ignore_ascii_case(name))
        }
        Node::Name(_) => name_text(type_node).eq_ignore_ascii_case(name),
        _ => false,
    }
}
