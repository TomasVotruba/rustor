//! Reads the Sensio access attributes and builds the IsGranted attribute.

use php_parser::ast::{Arena, Attribute, Node};
use php_parser::visitor::nsresolver::resolved_name;

use crate::rule::internal::doctrineannotation::parse_attribute;
use crate::rule::internal::phpstring;

pub const SECURITY_ATTRIBUTE: &str = "Sensio\\Bundle\\FrameworkExtraBundle\\Configuration\\Security";
pub const IS_GRANTED_ATTRIBUTE: &str = "Sensio\\Bundle\\FrameworkExtraBundle\\Configuration\\IsGranted";

/// The role a single `is_granted('ROLE')` or `has_role('ROLE')` expression checks.
pub fn access_right(expression: &str) -> Option<String> {
    let rest = expression
        .strip_prefix("is_granted('")
        .or_else(|| expression.strip_prefix("has_role('"))?;
    let role = rest.strip_suffix("')")?;
    (!role.is_empty() && role.bytes().all(|byte| byte.is_ascii_alphabetic() || byte == b'_')).then(|| role.to_string())
}

/// The string literal a `#[Security(...)]` attribute passes first.
pub fn security_expression(attribute: &Attribute<'_>) -> Option<String> {
    let resolved = attribute.name.as_ref().and_then(resolved_name).unwrap_or_default();
    if resolved.strip_prefix('\\').unwrap_or(resolved) != SECURITY_ATTRIBUTE {
        return None;
    }
    let Some(Node::Argument(argument)) = attribute.args.as_deref()?.first() else {
        return None;
    };
    let Some(Node::ScalarString(literal)) = argument.expr.as_ref() else {
        return None;
    };
    let (value, _) = phpstring::decode(literal.value.unwrap_or_default())?;
    String::from_utf8(value).ok()
}

/// Builds `#[\...\IsGranted('ROLE')]`.
pub fn is_granted<'a>(arena: &'a Arena, access_right: &str) -> Option<Node<'a>> {
    parse_attribute(arena, &format!("\\{IS_GRANTED_ATTRIBUTE}('{access_right}')"))
}

#[cfg(test)]
mod tests {
    use super::access_right;

    #[test]
    fn reads_single_role_checks() {
        assert_eq!(access_right("is_granted('ROLE_ADMIN')").as_deref(), Some("ROLE_ADMIN"));
        assert_eq!(access_right("has_role('ROLE_USER')").as_deref(), Some("ROLE_USER"));
        assert_eq!(access_right("is_granted('ROLE_1')"), None);
        assert_eq!(access_right("is_granted('A') and is_granted('B')"), None);
    }
}
