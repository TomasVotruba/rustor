//! The call checks shared by the Pest rules.

use php_parser::ast::{Arena, Argument, ExprMethodCall, ExprPropertyFetch, IntoNode, Node, Vec};
use php_parser::token::TokenId;

use crate::classresolver::Registry;

use super::callarg::positional_arguments;
use super::flow::{Atom, Type, TypeMap};
use super::funccall::single_name_part;
use super::nodeutil::{identifier, identifier_name, move_leading_trivia, text};
use super::nodewalk::{inspect_mut, set_leading_trivia};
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

/// Whether a method call chain starts at an `it()` or `test()` call with a closure. Without one, `test()` may return
/// the running test case instead of a test call.
pub fn is_rooted_in_test_call_with_closure(mut expr: &Node<'_>) -> bool {
    while let Node::ExprMethodCall(call) = expr {
        let Some(var) = call.var.as_ref() else {
            return false;
        };
        expr = var;
    }
    function_arguments(expr, &["it", "test"]).is_some_and(|arguments| {
        matches!(
            arguments[..],
            [_, Node::ExprClosure(_) | Node::ExprArrowFunction(_), ..]
        )
    })
}

/// Whether a chain of method calls and property fetches starts at an `expect()` call.
pub fn is_rooted_in_expect(mut expr: &Node<'_>) -> bool {
    loop {
        let var = match expr {
            Node::ExprMethodCall(call) => call.var.as_ref(),
            Node::ExprPropertyFetch(fetch) => fetch.var.as_ref(),
            _ => return is_function_call(expr, &["expect"]),
        };
        let Some(var) = var else {
            return false;
        };
        expr = var;
    }
}

/// Runs rewrite on each matcher that is the last one of its value in an `expect()` chain: the end of the chain, or
/// an `and()` with a new value, follows. Only those can get another value to check, as no later matcher reads it.
pub fn rewrite_last_matchers<'a>(
    root: &mut Node<'a>,
    rewrite: &mut dyn FnMut(&mut ExprMethodCall<'a>) -> bool,
) -> bool {
    let mut changed = false;
    inspect_mut(root, &mut |node| {
        let expr = match node {
            Node::StmtExpression(statement) => statement.expr.as_mut(),
            Node::StmtReturn(statement) => statement.expr.as_mut(),
            Node::ExprArrowFunction(function) => function.expr.as_mut(),
            _ => None,
        };
        if let Some(expr) = expr
            && is_rooted_in_expect(expr)
        {
            changed |= rewrite_chain(expr, true, rewrite);
        }
        true
    });
    changed
}

fn rewrite_chain<'a>(
    expr: &mut Node<'a>,
    is_last: bool,
    rewrite: &mut dyn FnMut(&mut ExprMethodCall<'a>) -> bool,
) -> bool {
    let is_and = method_call_named(expr, &["and"]).is_some();
    match expr {
        Node::ExprMethodCall(call) => {
            let changed = is_last && rewrite(call);
            call.var.as_mut().is_some_and(|var| rewrite_chain(var, is_and, rewrite)) || changed
        }
        Node::ExprPropertyFetch(fetch) => fetch.var.as_mut().is_some_and(|var| rewrite_chain(var, false, rewrite)),
        _ => false,
    }
}

/// Whether the node is `...->not`.
pub fn is_not(node: &Node<'_>) -> bool {
    matches!(node, Node::ExprPropertyFetch(fetch)
        if identifier_name(fetch.prop.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("not")))
}

/// The value given to the `expect()` or `and()` a matcher is called on, directly or with `not` in between.
pub fn expected_value<'t, 'a>(matcher: &'t ExprMethodCall<'a>) -> Option<&'t Node<'a>> {
    let mut expr = matcher.var.as_ref()?;
    if is_not(expr)
        && let Node::ExprPropertyFetch(fetch) = expr
    {
        expr = fetch.var.as_ref()?;
    }
    positional_arguments(value_arguments(expr)?)?.first()?.expr.as_ref()
}

fn value_arguments<'t, 'a>(expr: &'t Node<'a>) -> Option<&'t [Node<'a>]> {
    match expr {
        Node::ExprFunctionCall(call) if is_function_call(expr, &["expect"]) => call.args.as_deref(),
        Node::ExprMethodCall(call) if method_call_named(expr, &["and"]).is_some() => call.args.as_deref(),
        _ => None,
    }
}

/// The mutable twin of [`expected_value`], call it only when that one gives a value.
pub fn expected_value_mut<'t, 'a>(matcher: &'t mut ExprMethodCall<'a>) -> Option<&'t mut Node<'a>> {
    let mut expr = matcher.var.as_mut()?;
    if let Node::ExprPropertyFetch(fetch) = expr {
        expr = fetch.var.as_mut()?;
    }
    let arguments = match expr {
        Node::ExprFunctionCall(call) => call.args.as_mut()?,
        Node::ExprMethodCall(call) => call.args.as_mut()?,
        _ => return None,
    };
    match arguments.first_mut()? {
        Node::Argument(argument) => argument.expr.as_mut(),
        _ => None,
    }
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

/// Whether a matcher expects true, for `toBeTrue()` and `toBeFalse()` without `not` and with at most a message.
pub fn boolean_matcher(call: &ExprMethodCall<'_>) -> Option<bool> {
    let name = identifier_name(call.method.as_ref())?;
    let is_true = name.eq_ignore_ascii_case("toBeTrue");
    if !is_true && !name.eq_ignore_ascii_case("toBeFalse") || is_not(call.var.as_ref()?) {
        return None;
    }
    let arguments = positional_arguments(call.args.as_deref().unwrap_or_default())?;
    (arguments.len() <= 1).then_some(is_true)
}

/// The expressions a call of one of the named functions is given, all positional.
pub fn function_arguments<'t, 'a>(node: &'t Node<'a>, names: &[&str]) -> Option<std::vec::Vec<&'t Node<'a>>> {
    let Node::ExprFunctionCall(call) = node else {
        return None;
    };
    if !is_function_call(node, names) {
        return None;
    }
    positional_arguments(call.args.as_deref()?)?
        .into_iter()
        .map(|argument| argument.expr.as_ref())
        .collect()
}

/// Takes the expressions out of the arguments of a function call.
pub fn take_function_arguments<'a>(node: &mut Node<'a>) -> std::vec::Vec<Node<'a>> {
    let Node::ExprFunctionCall(call) = node else {
        return std::vec::Vec::new();
    };
    call.args
        .iter_mut()
        .flatten()
        .filter_map(|argument| match argument {
            Node::Argument(argument) => argument.expr.take(),
            _ => None,
        })
        .collect()
}

/// Whether the expression is a literal or a constant, the side of a comparison that is expected.
pub fn is_literal(expr: &Node<'_>) -> bool {
    matches!(
        expr,
        Node::ScalarString(_) | Node::ScalarLnumber(_) | Node::ScalarDnumber(_) | Node::ExprConstFetch(_)
    )
}

/// Whether the expression is a variable or its properties and literal items, that give the same value on each read.
pub fn is_repeatable(mut expr: &Node<'_>) -> bool {
    loop {
        let var = match expr {
            Node::ExprVariable(_) => return true,
            Node::ExprPropertyFetch(fetch) => fetch.var.as_ref(),
            Node::ExprArrayDimFetch(fetch) if fetch.dim.as_ref().is_some_and(is_literal) => fetch.var.as_ref(),
            _ => None,
        };
        let Some(var) = var else {
            return false;
        };
        expr = var;
    }
}

/// Whether every value of a known type is a number or a date, what the comparison matchers take.
pub fn is_comparable(expected: &Node<'_>, flow: &TypeMap, registry: &Registry) -> bool {
    flow.documented(expected).is_some_and(|known| {
        !known.is_never()
            && known.atoms().iter().all(|atom| match atom.base() {
                Atom::Int | Atom::Float => true,
                Atom::Class(name) => registry.is_subtype_of(&name, "DateTimeInterface"),
                _ => false,
            })
    })
}

/// Whether every value of a known type is an int or a float.
pub fn is_number(known: &Type) -> bool {
    !known.is_never()
        && known
            .atoms()
            .iter()
            .all(|atom| matches!(atom.base(), Atom::Int | Atom::Float))
}

/// Puts another value in the place of a check that still holds its first token.
pub fn replace_value<'a>(arena: &'a Arena, check: &mut Node<'a>, mut value: Node<'a>) {
    move_leading_trivia(arena, check, &mut value);
    *check = value;
}

/// Checks the value with another matcher, whose arguments go before the message.
pub fn replace_matcher<'a>(
    arena: &'a Arena,
    call: &mut ExprMethodCall<'a>,
    name: &str,
    arguments: std::vec::Vec<Node<'a>>,
    is_negated: bool,
) {
    if is_negated {
        negate(arena, call);
    }
    rename_method(arena, call, name);
    for argument in arguments.into_iter().rev() {
        prepend_argument(arena, call, argument);
    }
}

/// Puts `->not` before the matcher.
pub fn negate<'a>(arena: &'a Arena, call: &mut ExprMethodCall<'a>) {
    let not = ExprPropertyFetch {
        var: call.var.take(),
        object_operator_tkn: call.object_operator_tkn,
        prop: Some(identifier(arena, TokenId::T_STRING, "not")),
        ..Default::default()
    };
    call.var = Some(not.node(arena));
    call.object_operator_tkn = Some(tokens::token(arena, TokenId::T_OBJECT_OPERATOR, "->"));
}

/// Adds a first argument: it takes the whitespace of the one there, which moves behind a comma.
pub fn prepend_argument<'a>(arena: &'a Arena, call: &mut ExprMethodCall<'a>, mut argument: Node<'a>) {
    set_leading_trivia(arena, &mut argument, None);
    let arguments = call.args.get_or_insert_with(|| Vec::new_in(arena));
    if let Some(next) = arguments.first_mut() {
        move_leading_trivia(arena, next, &mut argument);
        set_leading_trivia(arena, next, tokens::whitespace(arena, " "));
        call.separator_tkns
            .get_or_insert_with(|| Vec::new_in(arena))
            .insert(0, tokens::char_token(arena, b','));
    }
    arguments.insert(
        0,
        Argument {
            expr: Some(argument),
            ..Default::default()
        }
        .node(arena),
    );
}
