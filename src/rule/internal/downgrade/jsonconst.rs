//! Removes global flag constants an older PHP lacks.

use std::collections::HashSet;

use php_parser::ast::{Arena, Node};
use php_parser::visitor::walk::walk;

use crate::rule::internal::funccall::{named, plain_string, single_name_part};
use crate::rule::internal::nodeutil::text;
use crate::rule::internal::nodewalk::inspect;
use crate::rule::internal::snippet::print;

use super::expression::{Parent, replace_expression, replace_with_parent};
use super::node_id;

/// Replaces each fetch of one of the global constants with 0 and drops it from
/// a `|` chain of flags, outside an `if (defined('...'))` on one of them,
/// where the constant is known to exist.
pub fn remove_constants<'a>(arena: &'a Arena, root: &mut Node<'a>, constants: &[&str]) {
    let guarded = defined_guarded(root, constants);
    replace_with_parent(root, &mut |node, parent| {
        if guarded.contains(&node_id(node)) {
            return None;
        }
        clean_flags(arena, node, parent, constants)
    });
}

/// The expression a constant fetch or a `|` chain becomes once the constants
/// are removed from it; none when none of them appears.
pub fn clean_flags<'a>(arena: &'a Arena, node: &mut Node<'a>, parent: Parent, constants: &[&str]) -> Option<Node<'a>> {
    match node {
        Node::ExprConstFetch(_) => {
            if !is_constant(node, constants) {
                return None;
            }
            replace_expression(arena, "0", node, parent)
        }
        Node::ExprBinaryBitwiseOr(_) => {
            let operands = bitwise_operands(node);
            let mut kept: Vec<String> = operands
                .iter()
                .filter(|operand| !is_constant(operand, constants))
                .map(|operand| print(operand))
                .collect();
            if kept.len() == operands.len() {
                return None;
            }
            if kept.is_empty() {
                kept.push("0".to_string());
            }
            replace_expression(arena, &kept.join(" | "), node, parent)
        }
        _ => None,
    }
}

/// Whether the expression is one of the constants or a `|` chain holding one.
pub fn has_constant(node: &Node<'_>, constants: &[&str]) -> bool {
    if matches!(node, Node::ExprBinaryBitwiseOr(_)) {
        return bitwise_operands(node)
            .iter()
            .any(|operand| is_constant(operand, constants));
    }
    is_constant(node, constants)
}

/// Whether node fetches one of the global constants.
pub fn is_constant(node: &Node<'_>, constants: &[&str]) -> bool {
    let Node::ExprConstFetch(const_fetch) = node else {
        return false;
    };
    single_name_part(const_fetch.r#const.as_ref()).is_some_and(|part| constants.contains(&text(part.value)))
}

/// The nodes, by [`node_id`], of every if statement whose condition is a
/// `defined()` check of one of the constants.
pub fn defined_guarded(root: &Node<'_>, constants: &[&str]) -> HashSet<usize> {
    let mut guarded = HashSet::new();
    inspect(root, &mut |node| {
        let Node::StmtIf(if_node) = node else {
            return true;
        };
        if !if_node
            .cond
            .as_ref()
            .is_some_and(|cond| is_defined_check(cond, constants))
        {
            return true;
        }
        walk(node, &mut |child| {
            guarded.insert(node_id(child));
        });
        false
    });
    guarded
}

fn is_defined_check(cond: &Node<'_>, constants: &[&str]) -> bool {
    let Some(call) = named(cond, "defined", 1) else {
        return false;
    };
    let Some(Node::Argument(argument)) = call.args.as_deref().and_then(<[Node<'_>]>::first) else {
        return false;
    };
    argument
        .expr
        .as_ref()
        .and_then(plain_string)
        .is_some_and(|name| constants.contains(&name))
}

/// Flattens a `|` chain into its operands, left to right.
fn bitwise_operands<'t, 'a>(node: &'t Node<'a>) -> Vec<&'t Node<'a>> {
    let Node::ExprBinaryBitwiseOr(bitwise_or) = node else {
        return vec![node];
    };
    let mut operands = Vec::new();
    operands.extend(bitwise_or.left.iter().flat_map(|left| bitwise_operands(left)));
    operands.extend(bitwise_or.right.iter().flat_map(|right| bitwise_operands(right)));
    operands
}
