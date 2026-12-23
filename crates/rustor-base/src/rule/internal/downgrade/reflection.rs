//! Tells an instance of a class, PHP's own reflection subclasses included.

use crate::rule::internal::scope::Scope;
use crate::rule::internal::types::Types;
use php_parser::ast::Node;

/// Whether expr is proven to hold a non-null instance of the target class,
/// PHP's own reflection subclasses included.
pub fn is_instance<'t, 'a>(resolver: &Types<'_>, expr: &Node<'_>, scope: &Scope<'t, 'a>, target: &str) -> bool {
    let names = match resolver.object_types(expr, scope) {
        Some(names) => names,
        None => match resolver.nullable_object_type(expr, scope) {
            Some((name, false)) => vec![name],
            _ => return false,
        },
    };
    !names.is_empty()
        && names
            .iter()
            .all(|name| resolver.is_subtype(name.strip_prefix('\\').unwrap_or(name), target))
}
