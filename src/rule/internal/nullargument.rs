//! Finds the arguments of a native function call that provably hold null - a `null` literal, or a variable
//! assigned one and never written again - and swaps them for the strict value the parameter expects.

use std::collections::HashMap;

use php_parser::ast::{Arena, Argument, ExprFunctionCall, IntoNode, Node, ScalarLnumber, ScalarString};
use php_parser::token::TokenId;

use super::funccall::{is_constant, single_name_part};
use super::literalvariable;
use super::nodeutil::text;
use super::nodewalk::{leading_token, set_leading_trivia};
use super::tokens;

/// Whether an expression is a `null` literal, in any casing.
pub fn is_null(expr: &Node<'_>) -> bool {
    is_constant(expr, "null")
}

/// The node as a call to the named global function, matched without regard to case, unless it spreads an
/// argument - a first-class callable `name(...)` among them - or holds a partial application placeholder.
pub fn called<'t, 'a>(node: &'t Node<'a>, name: &str) -> Option<&'t ExprFunctionCall<'a>> {
    let Node::ExprFunctionCall(call) = node else {
        return None;
    };
    let part = single_name_part(call.function.as_ref())?;
    if !text(part.value).eq_ignore_ascii_case(name) {
        return None;
    }
    for argument in call.args.iter().flatten() {
        let Node::Argument(argument) = argument else {
            return None;
        };
        if argument.variadic_tkn.is_some() || argument.placeholder_tkn.is_some() || argument.expr.is_none() {
            return None;
        }
    }
    Some(call)
}

/// The index of the argument a call passes for the parameter of the given name, named or at the given
/// position. No position matches only by name.
pub fn find_index(call: &ExprFunctionCall<'_>, name: &str, position: Option<usize>) -> Option<usize> {
    for (index, argument) in call.args.iter().flatten().enumerate() {
        let Node::Argument(argument) = argument else {
            continue;
        };
        match &argument.name {
            None if position == Some(index) => return Some(index),
            None => {}
            Some(Node::Identifier(identifier)) if text(identifier.value) == name => return Some(index),
            Some(_) => {}
        }
    }
    None
}

/// The argument a call passes for the parameter of the given name, named or at the given position. No
/// position matches only by name.
pub fn find<'t, 'a>(call: &'t ExprFunctionCall<'a>, name: &str, position: Option<usize>) -> Option<&'t Argument<'a>> {
    let index = find_index(call, name, position)?;
    match call.args.as_deref()?.get(index)? {
        Node::Argument(argument) => Some(argument),
        _ => None,
    }
}

/// Like [`find`], for an argument to change.
pub fn find_mut<'t, 'a>(
    call: &'t mut ExprFunctionCall<'a>,
    name: &str,
    position: Option<usize>,
) -> Option<&'t mut Argument<'a>> {
    let index = find_index(call, name, position)?;
    match call.args.as_mut()?.get_mut(index)? {
        Node::Argument(argument) => Some(argument),
        _ => None,
    }
}

/// Whether every argument of the call is positional, the shape a variable-tracking lookup needs.
pub fn positional(call: &ExprFunctionCall<'_>) -> bool {
    call.args
        .iter()
        .flatten()
        .all(|argument| !matches!(argument, Node::Argument(argument) if argument.name.is_some()))
}

/// Maps each variable, by [`literalvariable::address`], provably holding null that is passed at
/// argument_index of a positional call to the function with argument_count arguments.
pub fn variables<'t, 'a>(
    root: &'t Node<'a>,
    function: &str,
    argument_count: usize,
    argument_index: usize,
) -> HashMap<usize, &'t Node<'a>> {
    literalvariable::arguments(root, function, argument_count, argument_index, &is_null)
}

/// Puts the literal in place of the argument's value, keeping the whitespace and comments in front of it.
pub fn replace<'a>(arena: &'a Arena, argument: &mut Argument<'a>, mut literal: Node<'a>) {
    if let Some(leading) = argument.expr.as_ref().and_then(leading_token) {
        set_leading_trivia(arena, &mut literal, leading.free_floating);
    }
    argument.expr = Some(literal);
}

/// Builds a `''` literal.
pub fn empty_string(arena: &Arena) -> Node<'_> {
    let token = tokens::token(arena, TokenId::T_CONSTANT_ENCAPSED_STRING, "''");
    ScalarString {
        string_tkn: Some(token),
        value: token.value,
        ..Default::default()
    }
    .node(arena)
}

/// Builds a `0` literal.
pub fn zero(arena: &Arena) -> Node<'_> {
    let token = tokens::token(arena, TokenId::T_LNUMBER, "0");
    ScalarLnumber {
        number_tkn: Some(token),
        value: token.value,
        ..Default::default()
    }
    .node(arena)
}
