//! Resolves the declaration a `->method('name')` mock configuration targets.

use php_parser::ast::{ExprMethodCall, Node, StmtClass, StmtClassMethod};
use php_parser::visitor::nsresolver::resolved_name;

use crate::classsignature::{Collector, Method};
use crate::rule::internal::funccall::plain_string;
use crate::rule::internal::localcallee::is_this;
use crate::rule::internal::nodeutil::identifier_name;
use crate::rule::internal::nodewalk::inspect;

use super::expects::is_mock_object_type;
use super::mock_object::{method_assigned_values, property_type};

/// The TestCase methods whose first `X::class` argument is the class the
/// returned double extends or implements.
const DOUBLE_CREATORS: [&str; 5] = [
    "createmock",
    "createstub",
    "createpartialmock",
    "createconfiguredmock",
    "getmockforabstractclass",
];

/// The declaration a `->method('name')` call configures: the double is created
/// right there, held by a local variable assigned once, or held by a
/// `$this->property` that setUp() alone assigns or that is typed `X&MockObject`,
/// or returned by a method of the class typed `X&MockObject`.
/// An `->expects()` in between is looked through.
pub fn mocked_method<'s>(
    method_call: &ExprMethodCall<'_>,
    method: &StmtClassMethod<'_>,
    class: &StmtClass<'_>,
    signatures: Option<&'s Collector>,
) -> Option<&'s Method> {
    let signatures = signatures?;
    if !identifier_name(method_call.method.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("method")) {
        return None;
    }
    let [Node::Argument(argument)] = method_call.args.as_deref().unwrap_or_default() else {
        return None;
    };
    if argument.name.is_some() || argument.variadic_tkn.is_some() {
        return None;
    }
    let method_name = plain_string(argument.expr.as_ref()?)?;
    let mut receiver = method_call.var.as_ref()?;
    if let Node::ExprMethodCall(expects) = receiver
        && identifier_name(expects.method.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("expects"))
    {
        receiver = expects.var.as_ref()?;
    }
    let class_name = mocked_class(receiver, method, class)?;
    signatures.declared_method(&class_name, method_name)
}

fn mocked_class(receiver: &Node<'_>, method: &StmtClassMethod<'_>, class: &StmtClass<'_>) -> Option<String> {
    match receiver {
        Node::ExprMethodCall(call) => double_class(call, class),
        Node::ExprVariable(variable) => {
            let name = identifier_name(variable.name.as_ref())?;
            if name == "$this" {
                return None;
            }
            match method_assigned_values(method, name)?.as_slice() {
                [Node::ExprMethodCall(call)] => double_class(call, class),
                _ => None,
            }
        }
        Node::ExprPropertyFetch(fetch) => {
            if !is_this(fetch.var.as_ref()) {
                return None;
            }
            let name = identifier_name(fetch.prop.as_ref())?;
            property_type(class, &format!("${name}"))
                .and_then(intersected_class)
                .or_else(|| set_up_assigned_class(class, name))
        }
        _ => None,
    }
}

/// X from `$this->createMock(X::class)`, or from `$this->helper()` the class declares as `X&MockObject`.
fn double_class(call: &ExprMethodCall<'_>, class: &StmtClass<'_>) -> Option<String> {
    created_double_class(call).or_else(|| {
        if !is_this(call.var.as_ref()) {
            return None;
        }
        let name = identifier_name(call.method.as_ref())?;
        class.stmts.iter().flatten().find_map(|statement| match statement {
            Node::StmtClassMethod(helper)
                if identifier_name(helper.name.as_ref()).is_some_and(|helper| helper.eq_ignore_ascii_case(name)) =>
            {
                intersected_class(helper.return_type.as_ref()?)
            }
            _ => None,
        })
    })
}

/// X from `$this->createMock(X::class)` and its siblings.
fn created_double_class(call: &ExprMethodCall<'_>) -> Option<String> {
    let name = identifier_name(call.method.as_ref())?;
    if !is_this(call.var.as_ref()) || !DOUBLE_CREATORS.contains(&name.to_lowercase().as_str()) {
        return None;
    }
    let Some(Node::Argument(argument)) = call.args.as_deref().unwrap_or_default().first() else {
        return None;
    };
    if argument.name.is_some() || argument.variadic_tkn.is_some() {
        return None;
    }
    let Some(Node::ExprClassConstFetch(fetch)) = &argument.expr else {
        return None;
    };
    if !identifier_name(fetch.r#const.as_ref()).is_some_and(|constant| constant.eq_ignore_ascii_case("class")) {
        return None;
    }
    named_class(fetch.class.as_ref()?)
}

/// X from a declared `X&MockObject` type.
fn intersected_class(type_node: &Node<'_>) -> Option<String> {
    let Node::Intersection(intersection) = type_node else {
        return None;
    };
    let types = intersection.types.as_deref().unwrap_or_default();
    if types.len() != 2 {
        return None;
    }
    let index = types.iter().position(is_mock_object_type)?;
    named_class(&types[1 - index])
}

/// X from the only assignment to `$this->name` in the class, made right in
/// setUp(): `$this->name = $this->createMock(X::class)`.
fn set_up_assigned_class(class: &StmtClass<'_>, property_name: &str) -> Option<String> {
    let mut assigned = Vec::new();
    let mut in_set_up = true;
    for statement in class.stmts.iter().flatten() {
        let Node::StmtClassMethod(class_method) = statement else {
            continue;
        };
        let is_set_up =
            identifier_name(class_method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("setUp"));
        inspect(statement, &mut |node| {
            if !writes_property(node, property_name) {
                return true;
            }
            match node {
                Node::ExprAssign(assign) if is_set_up => assigned.push(assign.expr.as_ref()),
                _ => in_set_up = false,
            }
            true
        });
    }
    if !in_set_up {
        return None;
    }
    match assigned.as_slice() {
        [Some(Node::ExprMethodCall(call))] => created_double_class(call),
        _ => None,
    }
}

/// Whether the node is an assignment of any kind whose target is `$this->name`.
fn writes_property(node: &Node<'_>, property_name: &str) -> bool {
    let target = match node {
        Node::ExprAssign(assign) => assign.var.as_ref(),
        Node::ExprAssignReference(assign) => assign.var.as_ref(),
        Node::ExprAssignCoalesce(assign) => assign.var.as_ref(),
        _ => return false,
    };
    let Some(Node::ExprPropertyFetch(fetch)) = target else {
        return false;
    };
    is_this(fetch.var.as_ref()) && identifier_name(fetch.prop.as_ref()) == Some(property_name)
}

fn named_class(class: &Node<'_>) -> Option<String> {
    if !matches!(
        class,
        Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_)
    ) {
        return None;
    }
    let resolved = resolved_name(class)?;
    let resolved = resolved.strip_prefix('\\').unwrap_or(resolved);
    if matches!(resolved.to_lowercase().as_str(), "self" | "static" | "parent") {
        return None;
    }
    Some(resolved.to_string())
}
