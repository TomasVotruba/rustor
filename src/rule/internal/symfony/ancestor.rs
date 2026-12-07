//! Tells methods whose signature a parent class or interface fixes.

use php_parser::ast::StmtClassMethod;

use crate::classresolver::Registry;
use crate::rule::internal::nodeutil::identifier_name;
use crate::rule::internal::objecttype::Scope;

/// Whether a scanned parent class or interface of the scope's class declares the method, so its signature is fixed
/// by a contract.
pub fn declared_by_ancestor(
    class_registry: Option<&Registry>,
    scope: &Scope<'_, '_>,
    method: &StmtClassMethod<'_>,
) -> bool {
    let Some(class_registry) = class_registry else {
        return false;
    };
    let Some(name) = identifier_name(method.name.as_ref()) else {
        return true;
    };
    if !scope.parent_name.is_empty() && class_registry.inherits_visible_method(&scope.parent_name, name).0 {
        return true;
    }
    class_registry
        .interfaces_of(&scope.class_name)
        .iter()
        .any(|interface_name| {
            class_registry
                .lookup_method_parameter_names(interface_name, name)
                .is_some()
        })
}
