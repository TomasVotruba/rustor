//! Answers whether an expression is a bool literal.

use php_parser::ast::Node;

use super::funccall;

/// Whether an expression is the `true` literal, in any casing.
pub fn is_true(expr: &Node<'_>) -> bool {
    funccall::is_constant(expr, "true")
}

/// Whether an expression is the `false` literal, in any casing.
pub fn is_false(expr: &Node<'_>) -> bool {
    funccall::is_constant(expr, "false")
}
