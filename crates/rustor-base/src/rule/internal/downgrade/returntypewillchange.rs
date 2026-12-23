//! Tells a method that needs `#[\ReturnTypeWillChange]` once it loses its
//! return type.

use crate::rule::internal::scope::{Scope, is_anonymous_class};
use crate::rule::internal::types::Types;
use php_parser::ast::StmtClassMethod;

use crate::rule::internal::nodeutil::identifier_name;

/// Whether a method losing its return type implements a native ArrayAccess
/// method PHP 8.1 types, and so needs `#[\ReturnTypeWillChange]` to stay
/// silent there.
pub fn needs_return_type_will_change<'t, 'a>(
    method: &StmtClassMethod<'_>,
    scope: &Scope<'t, 'a>,
    resolver: &Types<'_>,
) -> bool {
    let Some(name) = identifier_name(method.name.as_ref()) else {
        return false;
    };
    if !name.eq_ignore_ascii_case("offsetGet") && !name.eq_ignore_ascii_case("getIterator") {
        return false;
    }
    if scope.class_name.is_empty() || is_anonymous_class(&scope.class_name) {
        return false;
    }
    resolver.is_subtype(&scope.class_name, "ArrayAccess")
}
