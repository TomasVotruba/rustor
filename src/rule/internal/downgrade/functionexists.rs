//! Marks the code a `function_exists()` check guards.

use std::collections::HashSet;

use php_parser::ast::Node;
use php_parser::visitor::walk::walk;

use crate::rule::internal::funccall::{named, plain_string};
use crate::rule::internal::nodewalk::inspect;

use super::node_id;

/// The nodes, by [`node_id`], that run only once `function_exists('<name>')`
/// held: the body of an if on it, and the right side of a `&&` it opens.
pub fn function_exists_guarded(root: &Node<'_>, name: &str) -> HashSet<usize> {
    let mut guarded = HashSet::new();
    inspect(root, &mut |node| {
        let marked = match node {
            Node::StmtIf(typed) if typed.cond.as_ref().is_some_and(|cond| is_function_exists(cond, name)) => {
                typed.stmt.as_ref()
            }
            Node::ExprBinaryBooleanAnd(typed)
                if typed.left.as_ref().is_some_and(|left| is_function_exists(left, name)) =>
            {
                typed.right.as_ref()
            }
            _ => None,
        };
        if let Some(marked) = marked {
            walk(marked, &mut |child| {
                guarded.insert(node_id(child));
            });
        }
        true
    });
    guarded
}

fn is_function_exists(cond: &Node<'_>, name: &str) -> bool {
    let Some(call) = named(cond, "function_exists", 1) else {
        return false;
    };
    let Some(Node::Argument(argument)) = call.args.as_deref().and_then(<[Node<'_>]>::first) else {
        return false;
    };
    argument
        .expr
        .as_ref()
        .and_then(plain_string)
        .is_some_and(|checked| checked.strip_prefix('\\').unwrap_or(checked).eq_ignore_ascii_case(name))
}
