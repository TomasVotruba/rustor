//! Proves a local variable assigned more than once an instance of a class, and reads what a local variable is
//! assigned.

use php_parser::ast::Node;

use super::instance::all_subtypes_of_any;
use crate::rule::internal::localvalue::assigned_values;
use crate::rule::internal::nodeutil::identifier_name;
use crate::rule::internal::nodewalk::inspect;
use crate::rule::internal::scope::Scope;
use crate::rule::internal::types::Types;
use crate::rule::internal::variablescope::has_hidden_access;

/// Like [`super::is_instance_of`], Rector's isObjectType() without the guessing, that also counts a local variable
/// assigned more than once when every assignment is such an instance.
pub fn is_instance_of_across_assignments<'t, 'a>(
    resolver: &Types<'_>,
    expr: &Node<'_>,
    scope: &Scope<'t, 'a>,
    classes: &[&str],
) -> bool {
    if let Some(types) = resolver.object_types(expr, scope) {
        return all_subtypes_of_any(resolver, &types, classes);
    }
    let Node::ExprVariable(variable) = expr else {
        return false;
    };
    let Some(name) = identifier_name(variable.name.as_ref()) else {
        return false;
    };
    if name == "$this" {
        return false;
    }
    let Some(values) = local_assigned_values(None, scope.function, name) else {
        return false;
    };
    if values.len() < 2 {
        return false;
    }
    values.iter().all(|value| {
        resolver
            .object_types(value, scope)
            .is_some_and(|types| all_subtypes_of_any(resolver, &types, classes))
    })
}

/// What a body of a method, a function or the file holds.
enum Body<'t, 'a> {
    Node(&'t Node<'a>),
    Statements(&'t [Node<'a>]),
}

/// What a local variable (named with its `$`) of a method or function is assigned, when plain assignments are its
/// only writes. Top-level code counts when root is given and nothing in it reaches a global.
pub fn local_assigned_values<'t, 'a>(
    root: Option<&'t Node<'a>>,
    function: Option<&'t Node<'a>>,
    name: &str,
) -> Option<Vec<&'t Node<'a>>> {
    let mut local = local_body(function);
    if function.is_none()
        && let Some(root) = root
        && !reaches_globals(root)
    {
        local = Some((Body::Node(root), &[][..]));
    }
    let (body, parameters) = local?;
    if declares_parameter(parameters, name) {
        return None;
    }
    match body {
        Body::Node(node) => {
            if has_hidden_access(node) {
                return None;
            }
            let (values, written) = assigned_values(node, name);
            (!written).then_some(values)
        }
        Body::Statements(statements) => {
            if statements.iter().any(has_hidden_access) {
                return None;
            }
            let (values, written) = statements_assigned_values(statements, name);
            (!written).then_some(values)
        }
    }
}

/// The right-hand sides of the plain assignments to the variable (named with its `$`) in the statements, and
/// whether it is also written any other way. Nested functions and classes are their own scopes.
pub(super) fn statements_assigned_values<'t, 'a>(statements: &'t [Node<'a>], name: &str) -> (Vec<&'t Node<'a>>, bool) {
    let mut all = Vec::new();
    for statement in statements {
        if matches!(
            statement,
            Node::StmtFunction(_)
                | Node::StmtClass(_)
                | Node::StmtTrait(_)
                | Node::StmtInterface(_)
                | Node::StmtEnum(_)
        ) {
            continue;
        }
        let (values, written) = assigned_values(statement, name);
        if written {
            return (Vec::new(), true);
        }
        all.extend(values);
    }
    (all, false)
}

type LocalBody<'t, 'a> = (Body<'t, 'a>, &'t [Node<'a>]);

/// The body and parameters of a method or function; a closure may import variables, so it is left out.
fn local_body<'t, 'a>(function: Option<&'t Node<'a>>) -> Option<LocalBody<'t, 'a>> {
    match function? {
        Node::StmtClassMethod(method) => Some((
            Body::Node(method.stmt.as_ref()?),
            method.params.as_deref().unwrap_or_default(),
        )),
        Node::StmtFunction(declared) => Some((
            Body::Statements(declared.stmts.as_deref().unwrap_or_default()),
            declared.params.as_deref().unwrap_or_default(),
        )),
        _ => None,
    }
}

fn declares_parameter(parameters: &[Node<'_>], name: &str) -> bool {
    parameters.iter().any(|parameter| {
        matches!(parameter, Node::Parameter(parameter)
            if matches!(&parameter.var, Some(Node::ExprVariable(variable))
                if identifier_name(variable.name.as_ref()) == Some(name)))
    })
}

/// Whether a `global` statement or `$GLOBALS` lets a function write a top-level variable.
fn reaches_globals(root: &Node<'_>) -> bool {
    let mut found = false;
    inspect(root, &mut |node| {
        match node {
            Node::StmtGlobal(_) => found = true,
            Node::ExprVariable(variable) if identifier_name(variable.name.as_ref()) == Some("$GLOBALS") => found = true,
            _ => {}
        }
        !found
    });
    found
}
