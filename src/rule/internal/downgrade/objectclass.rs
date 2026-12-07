//! Reads the one class an expression holds.

use php_parser::ast::Node;

use crate::rule::internal::objecttype::{Resolver, Scope};

/// The one class an expression is proven to hold a non-null instance of: a
/// nullable or null-defaulting type is declined.
pub fn exact_class<'t, 'a>(resolver: &Resolver<'t, 'a, '_>, expr: &Node<'_>, scope: &Scope<'t, 'a>) -> Option<String> {
    if let Some((_, true)) = resolver.nullable_object_type(expr, scope) {
        return None;
    }
    let mut names = resolver.object_types(expr, scope)?;
    if names.len() != 1 {
        return None;
    }
    names.pop()
}
