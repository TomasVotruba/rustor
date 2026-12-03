//! Walks a subtree and reaches the token carrying its leading trivia.

use php_parser::ast::{Arena, Node};
use php_parser::visitor::leading::leading_token_mut;
use php_parser::visitor::walk::for_each_child;
use php_parser::visitor::walk_mut::for_each_child_mut;

pub use php_parser::visitor::leading::leading_token;

use super::tokens::{self, Trivia};

/// Calls visit for every node of a subtree, root first, descending into a
/// node's children only when visit returns true.
pub fn inspect<'t, 'a>(node: &'t Node<'a>, visit: &mut dyn FnMut(&'t Node<'a>) -> bool) {
    if !visit(node) {
        return;
    }
    for_each_child(node, &mut |child| inspect(child, visit));
}

/// Like [`inspect`], with nodes the visit may change.
pub fn inspect_mut<'a>(node: &mut Node<'a>, visit: &mut dyn FnMut(&mut Node<'a>) -> bool) {
    if !visit(node) {
        return;
    }
    for_each_child_mut(node, &mut |child| inspect_mut(child, visit));
}

/// Puts the trivia ahead of the subtree, in place of what led it. A subtree
/// holding no token is left alone.
pub fn set_leading_trivia<'a>(arena: &'a Arena, node: &mut Node<'a>, trivia: Trivia<'a>) {
    if let Some(slot) = leading_token_mut(node) {
        *slot = tokens::with_trivia(arena, slot, trivia);
    }
}
