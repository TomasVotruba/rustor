//! Finds the variables bound by reference to a function's parameter or a closure's `use`, as Rector marks them: their
//! value can change from outside, e.g. after the closure is created.

use std::collections::HashSet;

use php_parser::ast::{Node, Vec as ArenaVec};
use php_parser::visitor::walk::for_each_child;

use super::nodeutil::{identifier_name, node_id};
use super::nodewalk::inspect;

/// The by-reference variables under a node, by address.
pub struct ByRefVariables {
    addresses: HashSet<usize>,
}

impl ByRefVariables {
    pub fn collect(root: &Node<'_>) -> Self {
        let mut addresses = HashSet::new();
        // the first scope is the code outside any function
        visit(root, &mut vec![Vec::new()], &mut addresses);
        ByRefVariables { addresses }
    }

    /// Whether the expression mentions one of them.
    pub fn mentioned_in(&self, expr: &Node<'_>) -> bool {
        let mut found = false;
        inspect(expr, &mut |node| {
            found |= self.addresses.contains(&node_id(node));
            !found
        });
        found
    }

    /// Whether the expression mentions one of them outside `isset()` and `empty()`.
    pub fn mentioned_outside_isset(&self, expr: &Node<'_>) -> bool {
        let mut found = false;
        inspect(expr, &mut |node| {
            if matches!(node, Node::ExprIsset(_) | Node::ExprEmpty(_)) {
                return false;
            }
            found |= self.addresses.contains(&node_id(node));
            !found
        });
        found
    }
}

/// Walks the tree with the by-reference names of each enclosing function.
fn visit(node: &Node<'_>, scopes: &mut Vec<Vec<String>>, addresses: &mut HashSet<usize>) {
    if let Node::ExprVariable(variable) = node
        && let Some(name) = identifier_name(variable.name.as_ref())
        && scopes.iter().flatten().any(|known| known == name)
    {
        addresses.insert(node_id(node));
    }
    let names = match node {
        Node::StmtFunction(function) => Some(params(&function.params)),
        Node::StmtClassMethod(method) => Some(params(&method.params)),
        Node::ExprArrowFunction(function) => Some(params(&function.params)),
        Node::ExprClosure(closure) => {
            let used = uses(&closure.uses);
            // the variable is bound by reference in the outer functions as well, and outside them only when the
            // closure is created there
            let skip = usize::from(scopes.len() > 1);
            for scope in scopes.iter_mut().skip(skip) {
                scope.extend(used.iter().cloned());
            }
            let mut names = params(&closure.params);
            names.extend(used);
            Some(names)
        }
        _ => None,
    };
    let is_function = names.is_some();
    scopes.extend(names);
    for_each_child(node, &mut |child| visit(child, scopes, addresses));
    if is_function {
        scopes.pop();
    }
    // both sides of `$a = &$b` share the value from now on
    if let Node::ExprAssignReference(assign) = node
        && let Some(scope) = scopes.last_mut()
    {
        scope.extend(
            [assign.var.as_ref(), assign.expr.as_ref()]
                .into_iter()
                .filter_map(base_variable_name),
        );
    }
    // a function, method or class called by a dynamic name can take its arguments by reference; they are read before the
    // call, so only the uses after it are marked
    if let Some(args) = dynamic_call_args(node)
        && let Some(scope) = scopes.last_mut()
    {
        scope.extend(args.iter().filter_map(argument_variable_name));
    }
}

/// The arguments of a call whose function, method or class is an expression.
fn dynamic_call_args<'n, 'a>(node: &'n Node<'a>) -> Option<&'n ArenaVec<'a, Node<'a>>> {
    let (callee, args) = match node {
        Node::ExprFunctionCall(call) => (call.function.as_ref(), &call.args),
        Node::ExprMethodCall(call) => (call.method.as_ref(), &call.args),
        Node::ExprNullsafeMethodCall(call) => (call.method.as_ref(), &call.args),
        Node::ExprStaticCall(call) => (call.call.as_ref(), &call.args),
        Node::ExprNew(new) => (new.class.as_ref(), &new.args),
        _ => return None,
    };
    let is_static_name = matches!(
        callee,
        None | Some(
            Node::Name(_)
                | Node::NameFullyQualified(_)
                | Node::NameRelative(_)
                | Node::Identifier(_)
                | Node::StmtClass(_)
        )
    );
    if is_static_name { None } else { args.as_ref() }
}

/// The variable an argument passes, also as the base of an array item.
fn argument_variable_name(arg: &Node<'_>) -> Option<String> {
    let Node::Argument(argument) = arg else {
        return None;
    };
    base_variable_name(argument.expr.as_ref())
}

/// The name of a variable, also as the base of an array item.
fn base_variable_name(mut expr: Option<&Node<'_>>) -> Option<String> {
    while let Some(Node::ExprArrayDimFetch(fetch)) = expr {
        expr = fetch.var.as_ref();
    }
    variable_name(expr)
}

fn params(params: &Option<ArenaVec<'_, Node<'_>>>) -> Vec<String> {
    let by_reference = params.iter().flatten().filter_map(|param| match param {
        Node::Parameter(parameter) if parameter.ampersand_tkn.is_some() => variable_name(parameter.var.as_ref()),
        _ => None,
    });
    by_reference.collect()
}

fn uses(uses: &Option<ArenaVec<'_, Node<'_>>>) -> Vec<String> {
    let by_reference = uses.iter().flatten().filter_map(|closure_use| match closure_use {
        Node::ExprClosureUse(closure_use) if closure_use.ampersand_tkn.is_some() => {
            variable_name(closure_use.var.as_ref())
        }
        _ => None,
    });
    by_reference.collect()
}

fn variable_name(node: Option<&Node<'_>>) -> Option<String> {
    match node {
        Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()).map(str::to_string),
        _ => None,
    }
}
