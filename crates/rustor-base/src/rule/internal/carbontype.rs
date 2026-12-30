//! Proves an expression a Carbon date.

use php_parser::ast::Node;

use super::flow::Atom;
use super::scope::Scope;
use super::types::Types;

const CARBON_INTERFACE: &str = "Carbon\\CarbonInterface";

/// Whether an expression holds a Carbon date or null, as Rector's `isObjectType()` allows.
pub fn is_carbon_or_null(types: &Types<'_>, expr: &Node<'_>, scope: &Scope<'_, '_>) -> bool {
    types
        .documented_object_types(expr, scope)
        .is_some_and(|names| types.all_subtypes(&names, CARBON_INTERFACE))
}

/// Whether an expression holds a Carbon date and is never null.
pub fn is_carbon(types: &Types<'_>, expr: &Node<'_>, scope: &Scope<'_, '_>) -> bool {
    let known = types.documented(expr).or_else(|| types.bound(expr));
    !known.is_some_and(|known| known.atoms().contains(&Atom::Null)) && is_carbon_or_null(types, expr, scope)
}
