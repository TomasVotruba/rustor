//! Proves an expression an instance of a Symfony class, knowing the parents of the framework classes the project
//! never scans.

use php_parser::ast::Node;

use crate::rule::internal::nodeutil::identifier_name;
use crate::rule::internal::objecttype::{Resolver, Scope};

pub const REQUEST_CLASS: &str = "Symfony\\Component\\HttpFoundation\\Request";
pub const RESPONSE_CLASS: &str = "Symfony\\Component\\HttpFoundation\\Response";
pub const PARAMETER_BAG_CLASS: &str = "Symfony\\Component\\HttpFoundation\\ParameterBag";

/// The parent of the Symfony classes the rules ask about, which sit in vendor/ and so are never scanned.
const FRAMEWORK_PARENTS: &[(&str, &str)] = &[
    ("Symfony\\Component\\HttpFoundation\\JsonResponse", RESPONSE_CLASS),
    ("Symfony\\Component\\HttpFoundation\\RedirectResponse", RESPONSE_CLASS),
    ("Symfony\\Component\\HttpFoundation\\BinaryFileResponse", RESPONSE_CLASS),
    ("Symfony\\Component\\HttpFoundation\\StreamedResponse", RESPONSE_CLASS),
    (
        "Symfony\\Component\\HttpFoundation\\EventStreamResponse",
        "Symfony\\Component\\HttpFoundation\\StreamedResponse",
    ),
    (
        "Symfony\\Component\\HttpFoundation\\StreamedJsonResponse",
        "Symfony\\Component\\HttpFoundation\\StreamedResponse",
    ),
    ("Symfony\\Component\\HttpFoundation\\InputBag", PARAMETER_BAG_CLASS),
    ("Symfony\\Component\\HttpFoundation\\FileBag", PARAMETER_BAG_CLASS),
    ("Symfony\\Component\\HttpFoundation\\ServerBag", PARAMETER_BAG_CLASS),
];

/// Whether the class is target or proven to extend it, through the scanned classes or the known Symfony parents.
pub fn is_subtype(resolver: &Resolver<'_, '_, '_>, name: &str, target: &str) -> bool {
    let name = name.strip_prefix('\\').unwrap_or(name);
    let target = target.strip_prefix('\\').unwrap_or(target);
    if resolver.is_subtype(name, target) {
        return true;
    }
    FRAMEWORK_PARENTS
        .iter()
        .any(|(child, parent)| parent.eq_ignore_ascii_case(target) && is_subtype(resolver, name, child))
}

/// Whether every class the expression may hold is proven to extend one of the classes.
pub fn is_instance_of<'t, 'a>(
    resolver: &Resolver<'t, 'a, '_>,
    expr: &Node<'_>,
    scope: &Scope<'t, 'a>,
    classes: &[&str],
) -> bool {
    resolver
        .object_types(expr, scope)
        .is_some_and(|names| all_subtypes_of_any(resolver, &names, classes))
}

/// Whether names is not empty and each one is proven to extend one of the classes.
pub(super) fn all_subtypes_of_any(resolver: &Resolver<'_, '_, '_>, names: &[String], classes: &[&str]) -> bool {
    !names.is_empty()
        && names
            .iter()
            .all(|name| classes.iter().any(|class| is_subtype(resolver, name, class)))
}

/// The Request properties holding a ParameterBag.
const REQUEST_BAGS: &[&str] = &["query", "request", "attributes", "cookies", "files", "server"];

/// Whether the expression is proven to hold a ParameterBag: one of a Request's bag properties, or a typed value.
pub fn is_parameter_bag<'t, 'a>(resolver: &Resolver<'t, 'a, '_>, expr: &Node<'_>, scope: &Scope<'t, 'a>) -> bool {
    if let Node::ExprPropertyFetch(fetch) = expr
        && identifier_name(fetch.prop.as_ref()).is_some_and(|name| REQUEST_BAGS.contains(&name))
        && fetch
            .var
            .as_ref()
            .is_some_and(|receiver| is_instance_of(resolver, receiver, scope, &[REQUEST_CLASS]))
    {
        return true;
    }
    is_instance_of(resolver, expr, scope, &[PARAMETER_BAG_CLASS])
}
