//! Tells an instance of a class, PHP's own reflection subclasses included.

use php_parser::ast::Node;

use crate::rule::internal::objecttype::{Resolver, Scope};

/// The PHP reflection classes that extend another reflection class, with that
/// parent.
const REFLECTION_PARENTS: [(&str, &str); 4] = [
    ("reflectionobject", "ReflectionClass"),
    ("reflectionenum", "ReflectionClass"),
    ("reflectionenumunitcase", "ReflectionClassConstant"),
    ("reflectionenumbackedcase", "ReflectionEnumUnitCase"),
];

/// Whether expr is proven to hold a non-null instance of the target class,
/// PHP's own reflection subclasses included.
pub fn is_instance<'t, 'a>(
    resolver: &Resolver<'t, 'a, '_>,
    expr: &Node<'_>,
    scope: &Scope<'t, 'a>,
    target: &str,
) -> bool {
    let names = match resolver.object_types(expr, scope) {
        Some(names) => names,
        None => match resolver.nullable_object_type(expr, scope) {
            Some((name, false)) => vec![name],
            _ => return false,
        },
    };
    !names.is_empty() && names.iter().all(|name| is_subtype(resolver, name, target))
}

fn is_subtype(resolver: &Resolver<'_, '_, '_>, name: &str, target: &str) -> bool {
    let name = name.strip_prefix('\\').unwrap_or(name);
    if resolver.is_subtype(name, target) {
        return true;
    }
    let lowered = name.to_lowercase();
    REFLECTION_PARENTS
        .iter()
        .find(|(child, _)| *child == lowered)
        .is_some_and(|(_, parent)| is_subtype(resolver, parent, target))
}
