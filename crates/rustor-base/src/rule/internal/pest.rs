//! The call checks shared by the Pest rules.

use php_parser::ast::{Arena, ExprMethodCall, Node};

use super::callarg::positional_arguments;
use super::funccall::single_name_part;
use super::nodeutil::{identifier_name, text};
use super::nodewalk::inspect_mut;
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
