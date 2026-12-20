//! Tells Symfony controllers.

use super::instance::is_subtype;
use crate::rule::internal::classscope::Kind;
use crate::rule::internal::scope::Scope;
use crate::rule::internal::types::Types;

const CONTROLLER_CLASSES: &[&str] = &[
    "Symfony\\Bundle\\FrameworkBundle\\Controller\\Controller",
    "Symfony\\Bundle\\FrameworkBundle\\Controller\\AbstractController",
];

/// Whether the class is proven to extend a Symfony controller base class.
pub fn is_controller(resolver: &Types<'_>, class_name: &str) -> bool {
    CONTROLLER_CLASSES
        .iter()
        .any(|controller| is_subtype(resolver, class_name, controller))
}

/// Whether the scope sits in a controller class body.
pub fn in_controller<'t, 'a>(resolver: &Types<'_>, scope: &Scope<'t, 'a>) -> bool {
    scope.kind == Kind::Class && !scope.class_name.is_empty() && is_controller(resolver, &scope.class_name)
}

/// Whether the class is one of the Symfony controller base classes.
pub fn is_framework_controller(class_name: &str) -> bool {
    let class_name = class_name.strip_prefix('\\').unwrap_or(class_name);
    CONTROLLER_CLASSES
        .iter()
        .any(|controller| controller.eq_ignore_ascii_case(class_name))
}
