//! Reads of a call's argument list.

use php_parser::ast::{Argument, Node};

use super::phpstring::decode;

/// The arguments when every one is plain and positional: no name, spread,
/// by-reference mark or placeholder, so not a first-class callable either.
pub fn positional_arguments<'t, 'a>(arguments: &'t [Node<'a>]) -> Option<Vec<&'t Argument<'a>>> {
    let mut positional = Vec::with_capacity(arguments.len());
    for argument in arguments {
        let Node::Argument(argument) = argument else {
            return None;
        };
        if argument.name.is_some()
            || argument.variadic_tkn.is_some()
            || argument.ampersand_tkn.is_some()
            || argument.expr.is_none()
        {
            return None;
        }
        positional.push(&**argument);
    }
    Some(positional)
}

/// Whether a call's argument list is `(...)`, which yields a Closure.
pub fn is_first_class_callable(arguments: &[Node<'_>]) -> bool {
    arguments.iter().any(|argument| {
        matches!(argument, Node::Argument(argument) if argument.variadic_tkn.is_some() && argument.expr.is_none())
    })
}

/// The value of a plain string literal.
pub fn string_value(expr: &Node<'_>) -> Option<Vec<u8>> {
    let Node::ScalarString(literal) = expr else {
        return None;
    };
    decode(literal.value.unwrap_or_default()).map(|(value, _)| value)
}
