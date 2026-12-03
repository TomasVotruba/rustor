use php_parser::ast::{Arena, Argument, Node, Vec};
use php_parser::token::Token;

use crate::rule::internal::callarg;
use crate::rule::internal::nodeutil::identifier_name;
use crate::rule::internal::tokens;

/// Uniform access to the name and arguments of a method call or a static call.
pub struct CallParts<'t, 'a> {
    pub method: &'t mut Option<Node<'a>>,
    pub args: &'t mut Option<Vec<'a, Node<'a>>>,
    pub separator_tkns: &'t mut Option<Vec<'a, &'a Token<'a>>>,
    pub close_parenthesis_tkn: &'t mut Option<&'a Token<'a>>,
}

/// The parts of a method call or static call.
pub fn call_of<'t, 'a>(node: &'t mut Node<'a>) -> Option<CallParts<'t, 'a>> {
    match node {
        Node::ExprMethodCall(call) => Some(CallParts {
            method: &mut call.method,
            args: &mut call.args,
            separator_tkns: &mut call.separator_tkns,
            close_parenthesis_tkn: &mut call.close_parenthesis_tkn,
        }),
        Node::ExprStaticCall(call) => Some(CallParts {
            method: &mut call.call,
            args: &mut call.args,
            separator_tkns: &mut call.separator_tkns,
            close_parenthesis_tkn: &mut call.close_parenthesis_tkn,
        }),
        _ => None,
    }
}

/// The method name node and arguments of a method call or static call.
fn read_call<'t, 'a>(node: &'t Node<'a>) -> Option<(Option<&'t Node<'a>>, &'t [Node<'a>])> {
    match node {
        Node::ExprMethodCall(call) => Some((
            call.method.as_ref(),
            call.args.as_deref().unwrap_or_default(),
        )),
        Node::ExprStaticCall(call) => {
            Some((call.call.as_ref(), call.args.as_deref().unwrap_or_default()))
        }
        _ => None,
    }
}

/// The literal method name of a method, nullsafe method or static call, and
/// none for a computed name or another node.
pub fn call_name<'a>(call: &Node<'a>) -> Option<&'a str> {
    match call {
        Node::ExprMethodCall(typed) => identifier_name(typed.method.as_ref()),
        Node::ExprNullsafeMethodCall(typed) => identifier_name(typed.method.as_ref()),
        Node::ExprStaticCall(typed) => identifier_name(typed.call.as_ref()),
        _ => None,
    }
}

/// Sets the literal method name of a method, nullsafe method or static call.
pub fn rename_call<'a>(arena: &'a Arena, call: &mut Node<'a>, name: &str) {
    let method = match call {
        Node::ExprMethodCall(typed) => &mut typed.method,
        Node::ExprNullsafeMethodCall(typed) => &mut typed.method,
        Node::ExprStaticCall(typed) => &mut typed.call,
        _ => return,
    };
    let Some(Node::Identifier(identifier)) = method else {
        return;
    };
    let value: &'a str = arena.alloc_str(name);
    identifier.value = Some(value.as_bytes());
    if let Some(token) = identifier.identifier_tkn {
        identifier.identifier_tkn = Some(tokens::with_value(arena, token, name));
    }
}

/// The arguments of a method or static call whose name is one of names
/// (case-insensitive), or none for any other node and for a first-class
/// callable `name(...)`.
pub fn call_arguments<'t, 'a>(node: &'t Node<'a>, names: &[&str]) -> Option<&'t [Node<'a>]> {
    let (method, arguments) = read_call(node)?;
    if callarg::is_first_class_callable(arguments) {
        return None;
    }
    let name = identifier_name(method)?;
    names
        .iter()
        .any(|candidate| name.eq_ignore_ascii_case(candidate))
        .then_some(arguments)
}

/// The positional arguments of a method or static call, see
/// [`callarg::positional_arguments`], and none for any other node.
pub fn call_positional_arguments<'t, 'a>(node: &'t Node<'a>) -> Option<std::vec::Vec<&'t Argument<'a>>> {
    let (_, arguments) = read_call(node)?;
    callarg::positional_arguments(arguments)
}
