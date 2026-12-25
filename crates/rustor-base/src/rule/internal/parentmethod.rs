//! Ports Rector's ParentClassMethodTypeOverrideGuard::hasParentClassMethod for
//! the rules that type a method's parameters.

use std::collections::HashMap;

use php_parser::ast::{Node, StmtClassMethod};
use php_parser::visitor::nsresolver::resolved_name;

use super::nodeutil::{has_modifier, identifier_name};
use super::nodewalk::inspect;
use crate::classresolver::Registry;

/// Every method under root, by address, mapped to the class, trait or enum
/// declaring it.
pub fn owners<'t, 'a>(root: &'t Node<'a>) -> HashMap<usize, &'t Node<'a>> {
    let mut owners = HashMap::new();
    inspect(root, &mut |node| {
        let statements = match node {
            Node::StmtClass(class) => class.stmts.as_deref(),
            Node::StmtTrait(trait_node) => trait_node.stmts.as_deref(),
            Node::StmtEnum(enum_node) => enum_node.stmts.as_deref(),
            _ => return true,
        };
        for statement in statements.unwrap_or_default() {
            if let Node::StmtClassMethod(method) = statement {
                owners.insert(method_address(method), node);
            }
        }
        true
    });
    owners
}

/// The key of a method in [`owners`].
pub fn method_address(method: &StmtClassMethod<'_>) -> usize {
    std::ptr::from_ref(method) as usize
}

/// Whether a non-private method may be declared by a parent class or an
/// interface, or its class has an ancestor the registry does not hold, which
/// Rector treats as declaring it.
pub fn has_parent_class_method(
    method: &StmtClassMethod<'_>,
    owner: Option<&Node<'_>>,
    class_registry: &Registry,
) -> bool {
    if has_modifier(method, "private") {
        return false;
    }
    let Some(method_name) = identifier_name(method.name.as_ref()) else {
        return true;
    };
    let (extends, implements) = match owner {
        Some(Node::StmtClass(class)) => (class.extends.as_ref(), class.implements.as_deref()),
        Some(Node::StmtEnum(enum_node)) => (None, enum_node.implements.as_deref()),
        Some(Node::StmtTrait(_)) => return false,
        _ => return true,
    };
    // an interface declares public methods only
    let is_public = !has_modifier(method, "protected");
    // the registry does not list an interface's methods, so any interface
    // implemented may declare this one
    if is_public && !implements.unwrap_or_default().is_empty() {
        return true;
    }
    let Some(extends) = extends else {
        return false;
    };
    let Some(parent_name) = resolved_name(extends) else {
        return true;
    };
    let (found, resolvable) = class_registry.inherits_visible_method(parent_name, method_name);
    found || !resolvable || (is_public && !class_registry.interfaces_of(parent_name).is_empty())
}
