//! Reads of the object a call is made on.

use php_parser::ast::Node;

use super::nodeutil::identifier_name;

/// Whether the node is the `$this` variable.
pub fn is_this(node: Option<&Node<'_>>) -> bool {
    match node {
        Some(Node::ExprVariable(variable)) => {
            identifier_name(variable.name.as_ref()) == Some("$this")
        }
        _ => false,
    }
}
