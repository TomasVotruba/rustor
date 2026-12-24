//! Tells whether changing a native type in a method signature may break a related declaration.

use php_parser::ast::{Node, StmtClass, StmtClassMethod};
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use crate::classresolver::Registry;
use crate::rule::internal::classscope::has_final_modifier;
use crate::rule::internal::nodeutil::{has_modifier_in, identifier_name, text};

/// Whether changing a native type in the method's signature may break a related declaration: an ancestor or
/// interface may declare the method, or a subclass may override it. An interface counts as free unless it extends
/// another, since an untyped implementation stays compatible with a typed contract; a trait is always locked, its
/// users being unknown.
pub fn signature_locked(
    class_like: Option<&Node<'_>>,
    method: &StmtClassMethod<'_>,
    class_registry: Option<&Registry>,
) -> bool {
    let Some(method_name) = identifier_name(method.name.as_ref()) else {
        return true;
    };
    match class_like {
        Some(Node::StmtInterface(interface)) => interface.extends.as_ref().is_some_and(|extends| !extends.is_empty()),
        Some(Node::StmtClass(class)) => {
            if class
                .implements
                .as_ref()
                .is_some_and(|implements| !implements.is_empty())
            {
                return true;
            }
            if let Some(extends) = class.extends.as_ref() {
                let Some(class_registry) = class_registry else {
                    return true;
                };
                let Some(parent_name) = resolved_name(extends) else {
                    return true;
                };
                let parent_name = parent_name.trim_start_matches('\\');
                let (found, resolvable) = class_registry.inherits_visible_method(parent_name, method_name);
                if found || !resolvable && vendor_may_declare(parent_name, method_name, class_registry) {
                    return true;
                }
            }
            may_be_overridden(class, method_name, class_registry)
        }
        _ => true,
    }
}

/// Whether the first ancestor outside the registry, a vendor class, declares the method or cannot be read whole.
fn vendor_may_declare(parent_name: &str, method_name: &str, class_registry: &Registry) -> bool {
    let outside = class_registry
        .parent_names(parent_name)
        .last()
        .copied()
        .unwrap_or(parent_name);
    class_registry.vendor_declares_method(outside, method_name) != Some(false)
}

/// Whether changing a property's native type may break a redeclaration in an
/// ancestor or a subclass.
pub fn property_locked(class: &StmtClass<'_>, property_name: &str, class_registry: &Registry) -> bool {
    if let Some(extends) = &class.extends {
        let Some(parent_name) = resolved_name(extends) else {
            return true;
        };
        let (found, resolvable) =
            class_registry.inherits_visible_property(parent_name.trim_start_matches('\\'), property_name);
        if found || !resolvable {
            return true;
        }
    }
    if has_final_modifier(class) {
        return false;
    }
    let Some(class_name) = attributes_resolved_name(&class.attributes) else {
        return true;
    };
    class_registry.is_extended(class_name.trim_start_matches('\\'))
}

/// [`signature_locked`] for narrowing a return type, which an interface's implementations may declare wider.
pub fn return_locked(
    class_like: Option<&Node<'_>>,
    method: &StmtClassMethod<'_>,
    class_registry: Option<&Registry>,
) -> bool {
    matches!(class_like, Some(Node::StmtInterface(_))) || signature_locked(class_like, method, class_registry)
}

fn may_be_overridden(class: &StmtClass<'_>, method_name: &str, class_registry: Option<&Registry>) -> bool {
    if has_final_modifier(class) || is_private(class, method_name) {
        return false;
    }
    let (Some(class_name), Some(class_registry)) = (attributes_resolved_name(&class.attributes), class_registry) else {
        return true;
    };
    let (declared, resolvable) =
        class_registry.descendant_declares_method(class_name.trim_start_matches('\\'), method_name);
    declared || !resolvable
}

fn is_private(class: &StmtClass<'_>, method_name: &str) -> bool {
    class.stmts.iter().flatten().any(|statement| {
        let Node::StmtClassMethod(method) = statement else {
            return false;
        };
        let Some(Node::Identifier(name)) = method.name.as_ref() else {
            return false;
        };
        text(name.value).eq_ignore_ascii_case(method_name) && has_modifier_in(method.modifiers.as_deref(), "private")
    })
}
