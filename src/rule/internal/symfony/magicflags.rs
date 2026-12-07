//! Builds the magic method flags of the PropertyAccess and PropertyInfo components.

use php_parser::ast::{Arena, Node};

use crate::rule::internal::snippet::parse_expression;

/// Builds the `\Class::MAGIC_GET | \Class::MAGIC_SET` flags standing in for a false magic-call boolean,
/// `\Class::MAGIC_CALL` leading them for a true one.
pub fn magic_flags<'a>(arena: &'a Arena, class_name: &str, magic_call: bool) -> Option<Node<'a>> {
    let prefix = format!("\\{class_name}::");
    let mut code = format!("{prefix}MAGIC_GET | {prefix}MAGIC_SET");
    if magic_call {
        code = format!("{prefix}MAGIC_CALL | {code}");
    }
    parse_expression(arena, &code)
}
