//! Compares names the way PHP does.

use php_parser::ast::Node;
use php_parser::visitor::nsresolver::resolved_name;

use crate::rule::internal::nodeutil::identifier_name;

/// Whether a name node resolves to the fully qualified class_name, compared without regard to case.
pub fn is_class_name(name: &Node<'_>, class_name: &str) -> bool {
    resolved_name(name).is_some_and(|resolved| {
        resolved
            .strip_prefix('\\')
            .unwrap_or(resolved)
            .eq_ignore_ascii_case(class_name)
    })
}

/// Whether node is an identifier spelling name, compared without regard to case as PHP compares method names.
pub fn is_identifier(node: Option<&Node<'_>>, name: &str) -> bool {
    identifier_name(node).is_some_and(|identifier| identifier.eq_ignore_ascii_case(name))
}
