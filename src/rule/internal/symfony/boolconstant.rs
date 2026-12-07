//! Reads boolean constants.

use php_parser::ast::Node;

use crate::rule::internal::nodeutil::text;

/// Reads a `true` or `false` constant, `\true` included.
pub fn bool_constant(node: &Node<'_>) -> Option<bool> {
    let Node::ExprConstFetch(fetch) = node else {
        return None;
    };
    let parts = match fetch.r#const.as_ref()? {
        Node::Name(name) => name.parts.as_deref(),
        Node::NameFullyQualified(name) => name.parts.as_deref(),
        _ => None,
    };
    let [Node::NamePart(part)] = parts.unwrap_or_default() else {
        return None;
    };
    match text(part.value).to_lowercase().as_str() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::bool_constant;
    use crate::testing::with_expression;

    #[test]
    fn reads_bool_constants() {
        for (code, expected) in [
            ("true", Some(true)),
            ("\\FALSE", Some(false)),
            ("null", None),
            ("$value", None),
        ] {
            assert_eq!(with_expression(code, bool_constant), expected, "{code}");
        }
    }
}
