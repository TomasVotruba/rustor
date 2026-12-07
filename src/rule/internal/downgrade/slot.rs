//! Reads a node's line indentation, walks its child slots and finds a
//! variable under it.

use php_parser::ast::Node;
use php_parser::visitor::walk_mut::for_each_child_mut;

use crate::rule::internal::nodeutil::identifier_name;
use crate::rule::internal::nodewalk::{indentation, inspect, leading_token};

/// The indentation of a node starting its own line; none for a node sharing
/// its line with code before it.
pub fn line_indentation(node: &Node<'_>) -> Option<String> {
    let leading = leading_token(node)?;
    leading
        .free_floating
        .unwrap_or_default()
        .iter()
        .any(|trivia| trivia.bytes().contains(&b'\n'))
        .then(|| indentation(node))
}

/// Hands every child slot of a node to visit, without descending.
pub fn each_slot<'a>(node: &mut Node<'a>, visit: &mut dyn FnMut(&mut Node<'a>)) {
    for_each_child_mut(node, visit);
}

/// Whether root mentions the variable, `$` included.
pub fn uses_variable(root: &Node<'_>, name: &str) -> bool {
    let mut used = false;
    inspect(root, &mut |node| {
        if let Node::ExprVariable(variable) = node
            && identifier_name(variable.name.as_ref()) == Some(name)
        {
            used = true;
        }
        !used
    });
    used
}
