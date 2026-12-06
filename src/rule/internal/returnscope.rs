//! Reads the variables of function-like bodies a return rule inspects.

use std::collections::HashSet;

use php_parser::ast::{Node, Vec};

use super::nodeutil::identifier_name;
use super::nodewalk::{inspect, inspect_mut};
use super::variablescope;

/// The name of a plain variable, `$` included.
pub fn variable_name<'a>(node: &Node<'a>) -> Option<&'a str> {
    let Node::ExprVariable(variable) = node else {
        return None;
    };
    identifier_name(variable.name.as_ref())
}

/// Rewrites one statement list, given the variables whose write must not be
/// dropped.
pub type ListRewriter<'r, 'a> = dyn FnMut(&mut Vec<'a, Node<'a>>, &HashSet<String>) + 'r;

/// Hands every statement list of each function-like body in root to rewrite,
/// unless blocked reports a node of that body. Code outside a function writes
/// globals, so it is never touched; a by-reference return or a hidden
/// variable access leaves the whole body alone.
pub fn rewrite<'a>(root: &mut Node<'a>, rewrite: &mut ListRewriter<'_, 'a>, blocked: &dyn Fn(&Node<'a>) -> bool) {
    inspect_mut(root, &mut |node| {
        let unsafe_names = match &*node {
            Node::StmtClassMethod(method) => match &method.stmt {
                Some(body @ Node::StmtStmtList(_)) if method.ampersand_tkn.is_none() && !skips(body, blocked) => {
                    Some(unsafe_variables(slice(&method.params), &[], body))
                }
                _ => None,
            },
            Node::StmtFunction(function) if function.ampersand_tkn.is_none() && !skips(node, blocked) => {
                Some(unsafe_variables(slice(&function.params), &[], node))
            }
            Node::ExprClosure(closure) if closure.ampersand_tkn.is_none() && !skips(node, blocked) => {
                Some(unsafe_variables(slice(&closure.params), slice(&closure.uses), node))
            }
            _ => None,
        };
        let Some(unsafe_names) = unsafe_names else {
            return true;
        };
        let statements = match node {
            Node::StmtClassMethod(method) => match &mut method.stmt {
                Some(Node::StmtStmtList(body)) => &mut body.stmts,
                _ => return true,
            },
            Node::StmtFunction(function) => &mut function.stmts,
            Node::ExprClosure(closure) => &mut closure.stmts,
            _ => return true,
        };
        if let Some(statements) = statements {
            rewrite_tree(statements, &unsafe_names, rewrite);
        }
        true
    });
}

fn slice<'t, 'a>(nodes: &'t Option<Vec<'a, Node<'a>>>) -> &'t [Node<'a>] {
    nodes.as_deref().unwrap_or_default()
}

fn skips<'a>(body: &Node<'a>, blocked: &dyn Fn(&Node<'a>) -> bool) -> bool {
    if variablescope::has_hidden_access(body) {
        return true;
    }
    let mut found = false;
    inspect(body, &mut |node| {
        if blocked(node) {
            found = true;
        }
        !found
    });
    found
}

/// Rewrites one statement list, then every block nested in it within the same
/// scope; nested function-likes are reached by the walk on their own.
fn rewrite_tree<'a>(
    statements: &mut Vec<'a, Node<'a>>,
    unsafe_names: &HashSet<String>,
    rewrite: &mut ListRewriter<'_, 'a>,
) {
    rewrite(statements, unsafe_names);
    for statement in statements.iter_mut() {
        rewrite_nested(statement, unsafe_names, rewrite);
    }
}

fn rewrite_nested<'a>(statement: &mut Node<'a>, unsafe_names: &HashSet<String>, rewrite: &mut ListRewriter<'_, 'a>) {
    let mut nested = |node: &mut Option<Node<'a>>, rewrite: &mut ListRewriter<'_, 'a>| {
        if let Some(node) = node {
            rewrite_nested(node, unsafe_names, rewrite);
        }
    };
    let mut tree = |statements: &mut Option<Vec<'a, Node<'a>>>, rewrite: &mut ListRewriter<'_, 'a>| {
        if let Some(statements) = statements {
            rewrite_tree(statements, unsafe_names, rewrite);
        }
    };
    match statement {
        Node::StmtStmtList(node) => tree(&mut node.stmts, rewrite),
        Node::StmtIf(node) => {
            nested(&mut node.stmt, rewrite);
            for else_if in node.else_if.iter_mut().flatten() {
                rewrite_nested(else_if, unsafe_names, rewrite);
            }
            nested(&mut node.r#else, rewrite);
        }
        Node::StmtElseIf(node) => nested(&mut node.stmt, rewrite),
        Node::StmtElse(node) => nested(&mut node.stmt, rewrite),
        Node::StmtFor(node) => nested(&mut node.stmt, rewrite),
        Node::StmtForeach(node) => nested(&mut node.stmt, rewrite),
        Node::StmtWhile(node) => nested(&mut node.stmt, rewrite),
        Node::StmtDo(node) => nested(&mut node.stmt, rewrite),
        Node::StmtSwitch(node) => {
            for case in node.cases.iter_mut().flatten() {
                rewrite_nested(case, unsafe_names, rewrite);
            }
        }
        Node::StmtCase(node) => tree(&mut node.stmts, rewrite),
        Node::StmtDefault(node) => tree(&mut node.stmts, rewrite),
        Node::StmtTry(node) => {
            tree(&mut node.stmts, rewrite);
            for catch in node.catches.iter_mut().flatten() {
                rewrite_nested(catch, unsafe_names, rewrite);
            }
            nested(&mut node.finally, rewrite);
        }
        Node::StmtCatch(node) => tree(&mut node.stmts, rewrite),
        Node::StmtFinally(node) => tree(&mut node.stmts, rewrite),
        _ => {}
    }
}

/// The variables bound to storage outside the local slot, whose last write a
/// caller, a closure or an array can still observe: a by-reference parameter
/// or closure use, a global, a static, and either side of a reference
/// assignment, foreach or destructuring anywhere in the body.
fn unsafe_variables(params: &[Node<'_>], uses: &[Node<'_>], body: &Node<'_>) -> HashSet<String> {
    let mut unsafe_names = HashSet::new();
    let mut mark = |node: Option<&Node<'_>>| {
        if let Some(name) = node.and_then(variable_name) {
            unsafe_names.insert(name.to_string());
        }
    };
    for param in params {
        if let Node::Parameter(parameter) = param
            && parameter.ampersand_tkn.is_some()
        {
            mark(parameter.var.as_ref());
        }
    }
    for closure_use in uses {
        if let Node::ExprClosureUse(closure_use) = closure_use
            && closure_use.ampersand_tkn.is_some()
        {
            mark(closure_use.var.as_ref());
        }
    }
    inspect(body, &mut |node| {
        match node {
            Node::StmtGlobal(global) => global.vars.iter().flatten().for_each(|variable| mark(Some(variable))),
            Node::StmtStaticVar(static_var) => mark(static_var.var.as_ref()),
            Node::ExprAssignReference(assign) => {
                mark(assign.var.as_ref());
                mark(assign.expr.as_ref());
            }
            Node::ExprClosureUse(closure_use) if closure_use.ampersand_tkn.is_some() => mark(closure_use.var.as_ref()),
            Node::StmtForeach(foreach) if foreach.ampersand_tkn.is_some() => mark(foreach.var.as_ref()),
            Node::ExprArrayItem(item) if item.ampersand_tkn.is_some() => mark(item.val.as_ref()),
            _ => {}
        }
        true
    });
    unsafe_names
}
