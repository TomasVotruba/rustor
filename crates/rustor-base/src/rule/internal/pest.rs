//! The call checks shared by the Pest upgrade rules.

use php_parser::ast::{Arena, ExprMethodCall, Node};

use super::funccall::single_name_part;
use super::nodeutil::{identifier_name, text};
use super::tokens;

/// Whether the node calls one of the named global functions, matched
/// unqualified or root-qualified and without regard to case.
pub fn is_function_call(node: &Node<'_>, names: &[&str]) -> bool {
    let Node::ExprFunctionCall(call) = node else {
        return false;
    };
    single_name_part(call.function.as_ref())
        .is_some_and(|part| names.iter().any(|name| text(part.value).eq_ignore_ascii_case(name)))
}

/// The node as a method call with a literal name equal to one of names,
/// without regard to case.
pub fn method_call_named<'t, 'a>(node: &'t Node<'a>, names: &[&str]) -> Option<&'t ExprMethodCall<'a>> {
    let Node::ExprMethodCall(call) = node else {
        return None;
    };
    let method_name = identifier_name(call.method.as_ref())?;
    names
        .iter()
        .any(|name| method_name.eq_ignore_ascii_case(name))
        .then_some(call)
}

/// Whether a method call chain starts at an `it()` or `test()` call.
pub fn is_rooted_in_test_call(mut expr: &Node<'_>) -> bool {
    while let Node::ExprMethodCall(call) = expr {
        let Some(var) = call.var.as_ref() else {
            return false;
        };
        expr = var;
    }
    is_function_call(expr, &["it", "test"])
}

/// Renames a method call's literal name in place.
pub fn rename_method<'a>(arena: &'a Arena, call: &mut ExprMethodCall<'a>, name: &str) {
    let Some(Node::Identifier(identifier)) = call.method.as_mut() else {
        return;
    };
    let value: &'a str = arena.alloc_str(name);
    identifier.value = Some(value.as_bytes());
    if let Some(token) = identifier.identifier_tkn {
        identifier.identifier_tkn = Some(tokens::with_value(arena, token, name));
    }
}
