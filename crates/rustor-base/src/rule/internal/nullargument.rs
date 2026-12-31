//! Finds the arguments of a native function call that provably hold null - a `null` literal, or a variable
//! assigned one and never written again - and swaps them for the strict value the parameter expects.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{
    Arena, Argument, ExprBinaryCoalesce, ExprClosure, ExprFunctionCall, IntoNode, Node, ScalarLnumber, ScalarString,
};
use php_parser::token::TokenId;

use super::flow::Atom;
use super::funccall::{is_constant, single_name_part};
use super::literalvariable;
use super::nodeutil::{identifier_name, node_id, text};
use super::nodewalk::{inspect, leading_token, set_leading_trivia};
use super::precedence;
use super::tokens;
use super::types::Types;
use super::variablescope::count_variable;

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

/// The expressions PHPStan reads as null: the ones the flow pass proves, and a variable a closure takes by reference
/// right after it was assigned null.
pub struct Nulls<'r> {
    types: Types<'r>,
    captured: HashSet<usize>,
}

impl<'r> Nulls<'r> {
    pub fn new(root: &Node<'_>, types: Types<'r>) -> Self {
        Nulls {
            types,
            captured: captured_by_reference(root, &is_null),
        }
    }

    pub fn holds(&self, expr: &Node<'_>) -> bool {
        is_null(expr)
            || self.captured.contains(&node_id(expr))
            || self.types.get(expr).is_some_and(|known| known.atoms() == [Atom::Null])
    }
}

/// The variables, by node id, a closure takes by reference and never assigns, when the last statement to name the
/// variable before the closure assigned it a value accept approves.
pub fn captured_by_reference(root: &Node<'_>, accept: &dyn Fn(&Node<'_>) -> bool) -> HashSet<usize> {
    let mut captured = HashSet::new();
    inspect(root, &mut |node| {
        let statements = match node {
            Node::Root(file) => file.stmts.as_deref(),
            Node::StmtNamespace(namespace) => namespace.stmts.as_deref(),
            Node::StmtStmtList(list) => list.stmts.as_deref(),
            Node::StmtFunction(function) => function.stmts.as_deref(),
            Node::ExprClosure(closure) => closure.stmts.as_deref(),
            _ => None,
        }
        .unwrap_or_default();
        for (index, statement) in statements.iter().enumerate() {
            inspect(statement, &mut |node| {
                let Node::ExprClosure(closure) = node else {
                    return true;
                };
                for used in closure.uses.iter().flatten() {
                    if let Node::ExprClosureUse(used) = used
                        && used.ampersand_tkn.is_some()
                        && let Some(name) = variable_name(used.var.as_ref())
                        && let Some(previous) = statements[..index]
                            .iter()
                            .rfind(|previous| count_variable(previous, name) > 0)
                        && assigned_value(previous, name).is_some_and(accept)
                    {
                        captured.extend(unassigned_reads(closure, name));
                    }
                }
                false
            });
        }
        true
    });
    captured
}

fn variable_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    match node {
        Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()),
        _ => None,
    }
}

/// The value of a `$name = <value>;` statement.
fn assigned_value<'t, 'a>(statement: &'t Node<'a>, name: &str) -> Option<&'t Node<'a>> {
    let Node::StmtExpression(statement) = statement else {
        return None;
    };
    match &statement.expr {
        Some(Node::ExprAssign(assign)) if variable_name(assign.var.as_ref()) == Some(name) => assign.expr.as_ref(),
        _ => None,
    }
}

/// The mentions of the variable in the closure's own scope, none when it is assigned there.
fn unassigned_reads(closure: &ExprClosure<'_>, name: &str) -> Vec<usize> {
    let mut reads = Vec::new();
    let mut is_assigned = false;
    for statement in closure.stmts.iter().flatten() {
        inspect(statement, &mut |node| {
            match node {
                Node::ExprVariable(_) if variable_name(Some(node)) == Some(name) => reads.push(node_id(node)),
                Node::ExprAssign(assign) => is_assigned |= variable_name(assign.var.as_ref()) == Some(name),
                Node::ExprAssignReference(assign) => is_assigned |= variable_name(assign.var.as_ref()) == Some(name),
                Node::ExprAssignCoalesce(assign) => is_assigned |= variable_name(assign.var.as_ref()) == Some(name),
                _ => {}
            }
            !matches!(node, Node::ExprClosure(_) | Node::ExprArrowFunction(_))
        });
    }
    if is_assigned { Vec::new() } else { reads }
}

/// Puts the literal in place of a `null` argument, keeping the whitespace and comments in front of it. Any other
/// value becomes `$value ?? <literal>`: it may change in a way the types do not see, as by another closure.
pub fn replace<'a>(arena: &'a Arena, argument: &mut Argument<'a>, mut literal: Node<'a>) {
    let Some(value) = argument.expr.take() else {
        return;
    };
    argument.expr = Some(if is_null(&value) {
        if let Some(leading) = leading_token(&value) {
            set_leading_trivia(arena, &mut literal, leading.free_floating);
        }
        literal
    } else {
        coalesce(arena, value, literal)
    });
}

/// Builds `$value ?? <literal>`.
pub fn coalesce<'a>(arena: &'a Arena, value: Node<'a>, mut literal: Node<'a>) -> Node<'a> {
    let space = tokens::whitespace(arena, " ");
    set_leading_trivia(arena, &mut literal, space);
    ExprBinaryCoalesce {
        left: Some(precedence::wrap_loose_right_edge(
            arena,
            value,
            precedence::COALESCE,
            false,
        )),
        op_tkn: Some(tokens::with_trivia(
            arena,
            tokens::token(arena, TokenId::T_COALESCE, "??"),
            space,
        )),
        right: Some(literal),
        ..Default::default()
    }
    .node(arena)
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
