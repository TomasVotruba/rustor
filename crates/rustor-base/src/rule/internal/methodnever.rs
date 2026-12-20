//! Body analysis for a method, function or closure that hands control back on
//! no path at all: it holds no `return` of its own and every path throws or
//! exits. Conservative - a loop, a switch or a try is never proven to throw.
//! A `@return` tag is ignored, as in Rector.
//!
//! A method already declaring `void` is narrowed to `never` too, but only in a
//! final class, and never a public method of a test case. A function's `void`
//! is always narrowed, as nothing can override it.

use std::collections::HashSet;

use php_parser::ast::{Arena, Node, StmtClass, StmtClassMethod};

use super::classscope::has_final_modifier;
use super::methodreturn::{add_type, collect_returns, contains_yield, type_identifier};
use super::nodeutil::{has_modifier, is_return_type_forbidden, text};
use super::nodewalk::{inspect, inspect_mut};

/// The statements of a body: a statement list's own, else the body itself.
pub fn body_statements<'t, 'a>(body: &'t Node<'a>) -> &'t [Node<'a>] {
    match body {
        Node::StmtStmtList(list) => list.stmts.as_deref().unwrap_or_default(),
        _ => std::slice::from_ref(body),
    }
}

/// Adds `never` to every method accept recognises that throws on every path.
/// accept decides on visibility; the remaining gating is handled here.
pub fn type_methods<'a>(arena: &'a Arena, root: &mut Node<'a>, accept: &dyn Fn(&StmtClassMethod<'a>) -> bool) {
    let void_narrowable = void_narrowable_methods(root);
    inspect_mut(root, &mut |node| {
        if let Node::StmtClassMethod(method) = node
            && is_typeable(method, accept, &void_narrowable)
        {
            add_type(arena, method, "never");
        }
        true
    });
}

fn is_typeable<'a>(
    method: &StmtClassMethod<'a>,
    accept: &dyn Fn(&StmtClassMethod<'a>) -> bool,
    void_narrowable: &HashSet<*const StmtClassMethod<'a>>,
) -> bool {
    let Some(body) = &method.stmt else {
        return false;
    };
    if let Some(return_type) = &method.return_type
        && (!is_named_type(return_type, "void") || !void_narrowable.contains(&std::ptr::from_ref(method)))
    {
        return false;
    }
    if matches!(body, Node::StmtNop(_)) || !accept(method) || has_modifier(method, "abstract") {
        return false;
    }
    if is_return_type_forbidden(method) {
        return false;
    }
    let statements = body_statements(body);
    !yields_in_own_scope(statements) && never_returns(statements)
}

/// The methods whose `void` may become `never`: those of a final class, but a
/// public method of a test case.
fn void_narrowable_methods<'a>(root: &Node<'a>) -> HashSet<*const StmtClassMethod<'a>> {
    let mut methods = HashSet::new();
    inspect(root, &mut |node| {
        let Node::StmtClass(class) = node else {
            return true;
        };
        if !has_final_modifier(class) {
            return true;
        }
        let test_case = extends_short_name(class).is_some_and(|name| name.ends_with("TestCase"));
        for statement in class.stmts.iter().flatten() {
            if let Node::StmtClassMethod(method) = statement
                && (!test_case || !is_public(method))
            {
                methods.insert(std::ptr::from_ref(&**method));
            }
        }
        true
    });
    methods
}

/// Adds `never` to every untyped or `void` function that throws on every path. A
/// function cannot be overridden, so nothing else gates it.
pub fn type_functions<'a>(arena: &'a Arena, root: &mut Node<'a>) {
    inspect_mut(root, &mut |node| {
        let Node::StmtFunction(function) = node else {
            return true;
        };
        let is_void = function
            .return_type
            .as_ref()
            .is_some_and(|node| is_named_type(node, "void"));
        if function.return_type.is_some() && !is_void {
            return true;
        }
        let statements = function.stmts.as_deref().unwrap_or_default();
        if !yields_in_own_scope(statements) && never_returns(statements) {
            function.return_type = Some(type_identifier(arena, "never"));
        }
        true
    });
}

/// Whether the statements end in a throw or exit and hold no `return` of their
/// own. A body with a branch is left to `void`, as in Rector.
pub fn never_returns(statements: &[Node<'_>]) -> bool {
    if statements
        .iter()
        .any(|statement| !collect_returns(statement).is_empty())
    {
        return false;
    }
    last_always_throws(statements) && !has_branch(statements)
}

/// Whether the statements hold a condition, a loop but `for`, or a catch, outside nested functions and classes.
fn has_branch(statements: &[Node<'_>]) -> bool {
    let mut found = false;
    for statement in statements {
        inspect(statement, &mut |node| {
            found |= matches!(
                node,
                Node::StmtIf(_)
                    | Node::StmtWhile(_)
                    | Node::StmtDo(_)
                    | Node::StmtForeach(_)
                    | Node::StmtSwitch(_)
                    | Node::StmtCatch(_)
                    | Node::ExprMatch(_)
            );
            !found
                && !matches!(
                    node,
                    Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_)
                )
        });
    }
    found
}

/// Whether a closure or function body earns `never`: no generator, and it
/// throws on every path without a `return`.
pub fn is_never_body(statements: &[Node<'_>]) -> bool {
    !statements.iter().any(contains_yield) && never_returns(statements)
}

/// Whether a statement throws or exits on every path.
fn always_throws(stmt: &Node<'_>) -> bool {
    match stmt {
        Node::StmtThrow(_) => true,
        Node::StmtExpression(node) => matches!(node.expr, Some(Node::ExprThrow(_) | Node::ExprExit(_))),
        Node::StmtStmtList(node) => last_always_throws(node.stmts.as_deref().unwrap_or_default()),
        Node::StmtIf(node) => {
            let (Some(body), Some(otherwise)) = (&node.stmt, &node.r#else) else {
                return false;
            };
            always_throws(body) && always_throws(otherwise) && node.else_if.iter().flatten().all(always_throws)
        }
        Node::StmtElseIf(node) => node.stmt.as_ref().is_some_and(always_throws),
        Node::StmtElse(node) => node.stmt.as_ref().is_some_and(always_throws),
        _ => false,
    }
}

fn last_always_throws(statements: &[Node<'_>]) -> bool {
    statements.last().is_some_and(always_throws)
}

/// Whether the statements yield in their own scope, skipping nested closures,
/// arrow functions, functions and classes.
pub fn yields_in_own_scope(statements: &[Node<'_>]) -> bool {
    let mut found = false;
    for statement in statements {
        inspect(statement, &mut |node| {
            match node {
                Node::ExprYield(_) | Node::ExprYieldFrom(_) => found = true,
                Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => {
                    return false;
                }
                _ => {}
            }
            !found
        });
        if found {
            return true;
        }
    }
    false
}

/// Whether a type is the bare name, as an identifier or a one-part name.
pub fn is_named_type(type_node: &Node<'_>, type_name: &str) -> bool {
    match type_node {
        Node::Identifier(identifier) => text(identifier.value).eq_ignore_ascii_case(type_name),
        Node::Name(name) => matches!(
            name.parts.as_deref(),
            Some([Node::NamePart(part)]) if text(part.value).eq_ignore_ascii_case(type_name)
        ),
        _ => false,
    }
}

fn is_public(method: &StmtClassMethod<'_>) -> bool {
    !has_modifier(method, "private") && !has_modifier(method, "protected")
}

/// The last part of the name a class extends, however it was written.
pub fn extends_short_name<'a>(class: &StmtClass<'a>) -> Option<&'a str> {
    let parts = match class.extends.as_ref()? {
        Node::Name(name) => name.parts.as_deref(),
        Node::NameFullyQualified(name) => name.parts.as_deref(),
        Node::NameRelative(name) => name.parts.as_deref(),
        _ => None,
    }?;
    match parts.last()? {
        Node::NamePart(part) => Some(text(part.value)),
        _ => None,
    }
}
