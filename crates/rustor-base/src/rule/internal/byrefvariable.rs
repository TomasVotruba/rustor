//! Finds the variables bound by reference to a function's parameter or a closure's `use`, as Rector marks them: their
//! value can change from outside, e.g. after the closure is created.

use std::collections::HashSet;

use php_parser::ast::{Node, Vec as ArenaVec};
use php_parser::visitor::walk::for_each_child;

use super::nodeutil::identifier_name;
use super::nodewalk::inspect;

/// The by-reference variables under a node, by address.
pub struct ByRefVariables {
    addresses: HashSet<usize>,
}

impl ByRefVariables {
    pub fn collect(root: &Node<'_>) -> Self {
        let mut addresses = HashSet::new();
        visit(root, &mut Vec::new(), &mut addresses);
        ByRefVariables { addresses }
    }

    /// Whether the expression mentions one of them.
    pub fn mentioned_in(&self, expr: &Node<'_>) -> bool {
        let mut found = false;
        inspect(expr, &mut |node| {
            found |= self.addresses.contains(&address(node));
            !found
        });
        found
    }

    /// Whether the expression mentions one of them outside `isset()` and `empty()`.
    pub fn mentioned_outside_isset(&self, expr: &Node<'_>) -> bool {
        let mut found = false;
        inspect(expr, &mut |node| {
            if matches!(node, Node::ExprIsset(_) | Node::ExprEmpty(_)) {
                return false;
            }
            found |= self.addresses.contains(&address(node));
            !found
        });
        found
    }
}

/// Walks the tree with the by-reference names of each enclosing function.
fn visit(node: &Node<'_>, scopes: &mut Vec<Vec<String>>, addresses: &mut HashSet<usize>) {
    if let Node::ExprVariable(variable) = node
        && let Some(name) = identifier_name(variable.name.as_ref())
        && scopes.iter().flatten().any(|known| known == name)
    {
        addresses.insert(address(node));
    }
    let names = match node {
        Node::StmtFunction(function) => Some(params(&function.params)),
        Node::StmtClassMethod(method) => Some(params(&method.params)),
        Node::ExprArrowFunction(function) => Some(params(&function.params)),
        Node::ExprClosure(closure) => {
            let used = uses(&closure.uses);
            // the variable is bound by reference in the outer functions as well
            for scope in scopes.iter_mut() {
                scope.extend(used.iter().cloned());
            }
            let mut names = params(&closure.params);
            names.extend(used);
            Some(names)
        }
        _ => None,
    };
    let is_function = names.is_some();
    scopes.extend(names);
    for_each_child(node, &mut |child| visit(child, scopes, addresses));
    if is_function {
        scopes.pop();
    }
}

fn params(params: &Option<ArenaVec<'_, Node<'_>>>) -> Vec<String> {
    let by_reference = params.iter().flatten().filter_map(|param| match param {
        Node::Parameter(parameter) if parameter.ampersand_tkn.is_some() => variable_name(parameter.var.as_ref()),
        _ => None,
    });
    by_reference.collect()
}

fn uses(uses: &Option<ArenaVec<'_, Node<'_>>>) -> Vec<String> {
    let by_reference = uses.iter().flatten().filter_map(|closure_use| match closure_use {
        Node::ExprClosureUse(closure_use) if closure_use.ampersand_tkn.is_some() => {
            variable_name(closure_use.var.as_ref())
        }
        _ => None,
    });
    by_reference.collect()
}

fn variable_name(node: Option<&Node<'_>>) -> Option<String> {
    match node {
        Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()).map(str::to_string),
        _ => None,
    }
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}
