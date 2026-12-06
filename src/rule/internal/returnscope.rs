//! Reads the variables of function-like bodies a return rule inspects.

use php_parser::ast::Node;

use super::nodeutil::identifier_name;

/// The name of a plain variable, `$` included.
pub fn variable_name<'a>(node: &Node<'a>) -> Option<&'a str> {
    let Node::ExprVariable(variable) = node else {
        return None;
    };
    identifier_name(variable.name.as_ref())
}
