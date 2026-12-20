//! Proves an expression in a test method holds a PHPUnit MockObject.

use php_parser::ast::{ExprMethodCall, Node, StmtClass, StmtClassMethod};

use crate::rule::internal::localcallee::is_this;
use crate::rule::internal::nodeutil::identifier_name;

use super::expects::is_mock_object_type;
use crate::rule::internal::localvalue::assigned_values;

/// The TestCase methods returning a MockObject; createStub() returns a Stub,
/// which takes no expectations.
const MOCK_CREATORS: [&str; 7] = [
    "createmock",
    "createpartialmock",
    "createconfiguredmock",
    "createtestproxy",
    "getmockforabstractclass",
    "getmockfortrait",
    "getmockfromwsdl",
];

/// The calls ending a getMockBuilder() chain with a MockObject.
const MOCK_BUILDER_FINISHERS: [&str; 3] = ["getmock", "getmockforabstractclass", "getmockfortrait"];

/// Whether the expression is proven to hold a PHPUnit MockObject inside the
/// given method of a test case: a mock creation call on `$this`, a local
/// variable only ever assigned one, or a `$this->property` whose declared type
/// is MockObject or an intersection with it.
pub fn is_mock_object(expr: &Node<'_>, method: &StmtClassMethod<'_>, class: &StmtClass<'_>) -> bool {
    match expr {
        Node::ExprMethodCall(call) => is_mock_creation(call),
        Node::ExprVariable(variable) => {
            let Some(name) = identifier_name(variable.name.as_ref()) else {
                return false;
            };
            if name == "$this" {
                return false;
            }
            match method_assigned_values(method, name).as_deref() {
                Some([Node::ExprMethodCall(call)]) => is_mock_creation(call),
                _ => false,
            }
        }
        Node::ExprPropertyFetch(fetch) => {
            if !is_this(fetch.var.as_ref()) {
                return false;
            }
            let Some(name) = identifier_name(fetch.prop.as_ref()) else {
                return false;
            };
            property_type(class, &format!("${name}")).is_some_and(is_mock_object_type)
        }
        _ => false,
    }
}

fn is_mock_creation(call: &ExprMethodCall<'_>) -> bool {
    let Some(name) = identifier_name(call.method.as_ref()) else {
        return false;
    };
    let lower = name.to_lowercase();
    if is_this(call.var.as_ref()) {
        return MOCK_CREATORS.contains(&lower.as_str());
    }
    if !MOCK_BUILDER_FINISHERS.contains(&lower.as_str()) {
        return false;
    }
    // walk the builder chain down to $this->getMockBuilder()
    let mut receiver = call.var.as_ref();
    loop {
        let Some(Node::ExprMethodCall(inner)) = receiver else {
            return false;
        };
        let Some(inner_name) = identifier_name(inner.method.as_ref()) else {
            return false;
        };
        if is_this(inner.var.as_ref()) {
            return inner_name.eq_ignore_ascii_case("getMockBuilder");
        }
        receiver = inner.var.as_ref();
    }
}

/// The values plainly assigned to the variable (named with its `$`) in the
/// method, none when it is also written another way or is a parameter.
pub(super) fn method_assigned_values<'t, 'a>(method: &'t StmtClassMethod<'a>, name: &str) -> Option<Vec<&'t Node<'a>>> {
    let is_parameter = method.params.iter().flatten().any(|param| {
        matches!(param, Node::Parameter(param) if matches!(&param.var, Some(Node::ExprVariable(variable))
            if identifier_name(variable.name.as_ref()) == Some(name)))
    });
    if is_parameter {
        return None;
    }
    let Some(body) = &method.stmt else {
        return Some(Vec::new());
    };
    let (values, written) = assigned_values(body, name);
    (!written).then_some(values)
}

/// The declared type of a property the class declares, promoted ones included.
pub(super) fn property_type<'t, 'a>(class: &'t StmtClass<'a>, variable_name: &str) -> Option<&'t Node<'a>> {
    for statement in class.stmts.iter().flatten() {
        match statement {
            Node::StmtPropertyList(list) => {
                for property in list.props.iter().flatten() {
                    let Node::StmtProperty(property) = property else {
                        continue;
                    };
                    if let Some(Node::ExprVariable(variable)) = &property.var
                        && identifier_name(variable.name.as_ref()) == Some(variable_name)
                    {
                        return list.r#type.as_ref();
                    }
                }
            }
            Node::StmtClassMethod(method) => {
                if !identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("__construct")) {
                    continue;
                }
                for parameter in method.params.iter().flatten() {
                    let Node::Parameter(parameter) = parameter else {
                        continue;
                    };
                    if parameter.modifiers.as_deref().unwrap_or_default().is_empty() {
                        continue;
                    }
                    if let Some(Node::ExprVariable(variable)) = &parameter.var
                        && identifier_name(variable.name.as_ref()) == Some(variable_name)
                    {
                        return parameter.r#type.as_ref();
                    }
                }
            }
            _ => {}
        }
    }
    None
}
