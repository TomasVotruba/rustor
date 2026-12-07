//! Walks the properties of every class-like and moves a property type into
//! its docblock.

use php_parser::ast::{Arena, Node, StmtPropertyList};
use php_parser::visitor::nsresolver::attributes_resolved_name;

use crate::rule::internal::docblock::property_leading_token_mut;
use crate::rule::internal::nodewalk::inspect_mut;

use super::typedoc::{add_doc_tag, has_var, sorted_doc_type};

/// Calls visit for every property list of every class and trait, with the
/// enclosing class's resolved name (empty for an anonymous class or a trait).
pub fn each_class_property<'a>(root: &mut Node<'a>, visit: &mut dyn FnMut(&mut StmtPropertyList<'a>, &str)) {
    inspect_mut(root, &mut |node| {
        let (statements, class_name) = match node {
            Node::StmtClass(class) => {
                let class_name = if class.name.is_some() {
                    attributes_resolved_name(&class.attributes).unwrap_or_default()
                } else {
                    ""
                };
                (&mut class.stmts, class_name)
            }
            Node::StmtTrait(class_like) => (&mut class_like.stmts, ""),
            _ => return true,
        };
        for statement in statements.iter_mut().flatten() {
            if let Node::StmtPropertyList(property) = statement {
                visit(property, class_name);
            }
        }
        true
    });
}

/// Drops the native type of a property, documenting it in a `@var` tag unless
/// the docblock already has one. False, leaving the property alone, when the
/// type cannot be spelled or the tag not written.
pub fn move_property_type_to_doc<'a>(arena: &'a Arena, property: &mut StmtPropertyList<'a>, class_name: &str) -> bool {
    let Some(type_node) = &property.r#type else {
        return false;
    };
    let Some(doc_type) = sorted_doc_type(type_node, class_name) else {
        return false;
    };
    if !add_doc_tag(
        arena,
        property_leading_token_mut(property),
        &format!("@var {doc_type}"),
        has_var,
    ) {
        return false;
    }
    property.r#type = None;
    true
}
