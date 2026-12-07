//! Matches a global function call and the argument PHP binds to a parameter.

use php_parser::ast::{Argument, ExprFunctionCall, Node};

use crate::rule::internal::callarg::is_first_class_callable;
use crate::rule::internal::funccall::single_name_part;
use crate::rule::internal::nodeutil::{identifier_name, text};

/// The node as a call to one of the named global functions, unqualified or
/// root-qualified, with the name it matched. A first class callable
/// `name(...)` does not match.
pub fn global_call<'t, 'a, 'n>(node: &'t Node<'a>, names: &[&'n str]) -> Option<(&'t ExprFunctionCall<'a>, &'n str)> {
    let Node::ExprFunctionCall(call) = node else {
        return None;
    };
    let name = matched_name(call, names)?;
    Some((call, name))
}

/// Like [`global_call`], with a call to change.
pub fn global_call_mut<'t, 'a, 'n>(
    node: &'t mut Node<'a>,
    names: &[&'n str],
) -> Option<(&'t mut ExprFunctionCall<'a>, &'n str)> {
    let Node::ExprFunctionCall(call) = node else {
        return None;
    };
    let name = matched_name(call, names)?;
    Some((call, name))
}

fn matched_name<'n>(call: &ExprFunctionCall<'_>, names: &[&'n str]) -> Option<&'n str> {
    if is_first_class_callable(call.args.as_deref().unwrap_or_default()) {
        return None;
    }
    let part = text(single_name_part(call.function.as_ref())?.value);
    names.iter().find(|name| part.eq_ignore_ascii_case(name)).copied()
}

/// The argument passed by name, or else positionally at the position, as PHP
/// binds a parameter. A call spreading an argument binds nothing reliably.
pub fn argument<'t, 'a>(arguments: &'t [Node<'a>], name: &str, position: usize) -> Option<&'t Argument<'a>> {
    match &arguments[argument_position(arguments, name, position)?] {
        Node::Argument(argument) => Some(argument),
        _ => None,
    }
}

/// Like [`argument`], the index of the argument in the list.
pub fn argument_position(arguments: &[Node<'_>], name: &str, position: usize) -> Option<usize> {
    for (index, argument) in arguments.iter().enumerate() {
        let Node::Argument(argument) = argument else {
            return None;
        };
        if argument.variadic_tkn.is_some() || argument.expr.is_none() {
            return None;
        }
        if argument.name.is_some() {
            if identifier_name(argument.name.as_ref()) == Some(name) {
                return Some(index);
            }
            continue;
        }
        if index == position {
            return Some(index);
        }
    }
    None
}
