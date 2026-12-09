//! Marks the code inside the body of a try statement.

use std::collections::HashSet;

use php_parser::ast::Node;

use crate::rule::internal::nodewalk::inspect;

use super::node_id;

/// The nodes, by [`node_id`], inside the body of a try statement, not counting
/// its catch and finally blocks, nor a function or class declared inside it.
pub fn in_try_block(root: &Node<'_>) -> HashSet<usize> {
    let mut marked = HashSet::new();
    mark_try(root, false, &mut marked);
    marked
}

fn mark_try(root: &Node<'_>, in_try: bool, marked: &mut HashSet<usize>) {
    inspect(root, &mut |node| {
        match node {
            Node::StmtTry(typed) => {
                if in_try {
                    marked.insert(node_id(node));
                }
                for statement in typed.stmts.iter().flatten() {
                    mark_try(statement, true, marked);
                }
                for catch in typed.catches.iter().flatten() {
                    mark_try(catch, in_try, marked);
                }
                if let Some(finally) = &typed.finally {
                    mark_try(finally, in_try, marked);
                }
                return false;
            }
            Node::StmtFunction(_)
            | Node::StmtClassMethod(_)
            | Node::ExprClosure(_)
            | Node::ExprArrowFunction(_)
            | Node::StmtClass(_)
            | Node::StmtTrait(_)
            | Node::StmtInterface(_)
            | Node::StmtEnum(_)
                if in_try && !std::ptr::eq(node, root) =>
            {
                mark_try(node, false, marked);
                return false;
            }
            _ => {}
        }
        if in_try {
            marked.insert(node_id(node));
        }
        true
    });
}
