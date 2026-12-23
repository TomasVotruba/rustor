//! Finds the property arguments bound to a by-reference parameter of a method
//! or constructor the project declares.

use std::collections::HashSet;

use php_parser::ast::{Argument, Node};

use super::writes::{node_id, reaches_property};
use rustor_base::classsignature::{Collector, Parameter};
use rustor_base::rector::FileContext;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::scope;

/// The methods of PHP's own classes declaring a by-reference parameter.
const NATIVE_BY_REFERENCE_METHODS: [&str; 4] = ["bindparam", "bindcolumn", "bind_param", "bind_result"];

/// The addresses of the property arguments passed to a by-reference parameter,
/// the method resolved from the object or class it is called on.
pub(super) fn by_reference_arguments(
    root: &Node<'_>,
    context: &FileContext<'_>,
    collector: Option<&Collector>,
) -> HashSet<usize> {
    let local;
    let collector = match collector {
        Some(collector) => collector,
        None => {
            let mut built = Collector::new();
            built.collect(root);
            local = built;
            &local
        }
    };

    let mut arguments = HashSet::new();
    let resolver = context.file_object_types(root);
    scope::walk(root, &mut |node, scope| {
        let (class_names, method_name, call_arguments) = match node {
            Node::ExprMethodCall(call) => (
                call.var.as_ref().and_then(|var| resolver.object_types(var, scope)),
                identifier_name(call.method.as_ref()),
                &call.args,
            ),
            Node::ExprNullsafeMethodCall(call) => (
                call.var.as_ref().and_then(|var| resolver.object_types(var, scope)),
                identifier_name(call.method.as_ref()),
                &call.args,
            ),
            Node::ExprStaticCall(call) => (
                call.class.as_ref().and_then(|class| resolver.class_types(class, scope)),
                identifier_name(call.call.as_ref()),
                &call.args,
            ),
            Node::ExprNew(new) => (
                new.class.as_ref().and_then(|class| resolver.class_types(class, scope)),
                Some("__construct"),
                &new.args,
            ),
            _ => return,
        };
        let Some(method_name) = method_name else {
            return;
        };
        let call_arguments = call_arguments.as_deref().unwrap_or_default();
        let method = match class_names.as_deref() {
            Some([class_name]) => collector.method(class_name, method_name),
            _ => None,
        };
        let Some(method) = method else {
            // a native method writing its argument, whatever object it is called on
            if NATIVE_BY_REFERENCE_METHODS.contains(&method_name.to_lowercase().as_str()) {
                for argument in call_arguments {
                    if let Node::Argument(typed) = argument
                        && reaches_property(typed.expr.as_ref())
                    {
                        arguments.insert(node_id(argument));
                    }
                }
            }
            return;
        };
        for (index, argument) in call_arguments.iter().enumerate() {
            let Node::Argument(typed) = argument else {
                continue;
            };
            if !reaches_property(typed.expr.as_ref()) {
                continue;
            }
            if bound_parameter(&method.params, index, typed).is_some_and(|parameter| parameter.by_reference) {
                arguments.insert(node_id(argument));
            }
        }
    });
    arguments
}

/// The parameter an argument binds to, by name or position.
fn bound_parameter<'p>(parameters: &'p [Parameter], index: usize, argument: &Argument<'_>) -> Option<&'p Parameter> {
    if argument.name.is_some() {
        let argument_name = identifier_name(argument.name.as_ref()).unwrap_or_default();
        return parameters
            .iter()
            .find(|parameter| parameter.name.strip_prefix('$').unwrap_or(&parameter.name) == argument_name);
    }
    parameters.get(index)
}
