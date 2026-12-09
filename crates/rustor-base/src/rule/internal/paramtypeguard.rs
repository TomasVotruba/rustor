//! Ports Rector's ParamTypeAddGuard.

use php_parser::ast::Node;

use super::nodeutil::identifier_name;
use super::nodewalk::inspect;

/// Whether a parameter, named with its `$`, may take a type: the body never
/// assigns it, nor mentions it in an if condition or a ternary. The walk
/// descends into nested scopes, as Rector's does.
pub fn is_legal(body: &Node<'_>, name: &str) -> bool {
    let mut legal = true;
    inspect(body, &mut |node| {
        let illegal = match node {
            Node::ExprAssign(assign) => is_variable(assign.var.as_ref(), name),
            Node::StmtIf(if_statement) => if_statement.cond.as_ref().is_some_and(|cond| mentions(cond, name)),
            Node::ExprTernary(_) => mentions(node, name),
            _ => false,
        };
        if illegal {
            legal = false;
        }
        legal
    });
    legal
}

fn mentions(node: &Node<'_>, name: &str) -> bool {
    let mut found = false;
    inspect(node, &mut |child| {
        if is_variable(Some(child), name) {
            found = true;
        }
        !found
    });
    found
}

fn is_variable(node: Option<&Node<'_>>, name: &str) -> bool {
    matches!(node, Some(Node::ExprVariable(variable)) if identifier_name(variable.name.as_ref()) == Some(name))
}
