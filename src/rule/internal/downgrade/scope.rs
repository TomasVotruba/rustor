//! Maps nodes to the variable scope they see and names the variables a rule
//! adds to one.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Arena, ExprVariable, IntoNode, Node};
use php_parser::token::TokenId;
use php_parser::visitor::walk::walk;

use crate::rule::internal::nodeutil::{identifier, identifier_name};
use crate::rule::internal::nodewalk::inspect;
use crate::rule::internal::variablescope::has_hidden_access;

use super::node_id;

/// Maps every node, by [`node_id`], to the function, method or closure whose
/// local variables it sees - the root for code outside any. An arrow function
/// shares its parent's scope, as it captures the variables it reads.
pub fn scopes<'t, 'a>(root: &'t Node<'a>) -> HashMap<usize, &'t Node<'a>> {
    let mut scopes = HashMap::new();
    walk_scope(root, &mut scopes);
    scopes
}

fn walk_scope<'t, 'a>(scope: &'t Node<'a>, scopes: &mut HashMap<usize, &'t Node<'a>>) {
    inspect(scope, &mut |node| {
        if !std::ptr::eq(node, scope) && opens_scope(node) {
            walk_scope(node, scopes);
            return false;
        }
        scopes.insert(node_id(node), scope);
        true
    });
}

fn opens_scope(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::StmtFunction(_) | Node::StmtClassMethod(_) | Node::ExprClosure(_)
    )
}

/// The names, `$` included, of every variable a scope mentions, nested
/// closures among them.
pub fn variable_names(scope: &Node<'_>) -> HashSet<String> {
    let mut names = HashSet::new();
    walk(scope, &mut |node| {
        if let Node::ExprVariable(variable) = node
            && let Some(name) = identifier_name(variable.name.as_ref())
        {
            names.insert(name.to_string());
        }
    });
    names
}

/// Whether a scope names all its variables, so a rule adding or overwriting
/// one can tell what it touches.
pub fn safe_scope(scope: &Node<'_>) -> bool {
    !has_hidden_access(scope)
}

/// `$base`, or `$base2`, `$base3`... when the name is taken, the way Rector
/// numbers a variable it adds.
pub fn counted_name(base: &str, taken: &HashSet<String>) -> String {
    let mut name = format!("${base}");
    let mut counter = 2;
    while taken.contains(&name) {
        name = format!("${base}{counter}");
        counter += 1;
    }
    name
}

/// Builds a `$name` variable node, name given with its `$`.
pub fn variable<'a>(arena: &'a Arena, name: &str) -> Node<'a> {
    ExprVariable {
        name: Some(identifier(arena, TokenId::T_VARIABLE, name)),
        ..Default::default()
    }
    .node(arena)
}

/// Whether a node opens a variable scope of its own.
pub fn is_function_like(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::StmtFunction(_) | Node::StmtClassMethod(_) | Node::ExprClosure(_) | Node::ExprArrowFunction(_)
    )
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::counted_name;

    #[test]
    fn counted_name_skips_taken_names() {
        let taken: HashSet<String> = ["$found".to_string(), "$found2".to_string()].into_iter().collect();
        assert_eq!(counted_name("found", &taken), "$found3");
        assert_eq!(counted_name("idx", &taken), "$idx");
    }
}
