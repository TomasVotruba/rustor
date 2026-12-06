//! Gathers the method names a subtree can reach: every literal method-call
//! name plus every string literal, which catches a `[$this, 'name']` callable.

use std::collections::HashSet;

use php_parser::ast::Node;

use crate::rule::internal::nodewalk;

/// Records into names the target of every method call and the value of every
/// string literal under root. Reports true when a call has a computed name,
/// which may reach a method the walk cannot see.
pub fn collect(root: Option<&Node<'_>>, names: &mut HashSet<String>) -> bool {
    let Some(root) = root else {
        return false;
    };
    let mut saw_dynamic = false;
    nodewalk::inspect(root, &mut |node| {
        let name_node = match node {
            Node::ExprMethodCall(call) => call.method.as_ref(),
            Node::ExprNullsafeMethodCall(call) => call.method.as_ref(),
            Node::ExprStaticCall(call) => call.call.as_ref(),
            Node::ScalarString(literal) => {
                names.insert(string_literal_value(literal.value.unwrap_or_default()));
                return true;
            }
            _ => return true,
        };
        match name_node {
            Some(Node::Identifier(identifier)) => {
                names.insert(String::from_utf8_lossy(identifier.value.unwrap_or_default()).into_owned());
            }
            Some(Node::ScalarString(_)) => {}
            _ => saw_dynamic = true,
        }
        true
    });
    saw_dynamic
}

/// Strips the surrounding quotes from a string scalar's raw token, so `'name'`
/// and `"name"` both yield `name`.
pub fn string_literal_value(raw: &[u8]) -> String {
    let value = String::from_utf8_lossy(raw);
    let bytes = value.as_bytes();
    if bytes.len() >= 2 {
        let (first, last) = (bytes[0], bytes[bytes.len() - 1]);
        if (first == b'\'' || first == b'"') && first == last {
            return value[1..value.len() - 1].to_string();
        }
    }
    value.into_owned()
}
