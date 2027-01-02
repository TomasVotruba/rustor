//! Finds the variables a call takes by reference, as Rector's ByRefArgAnalyzer does: the callee may write them.

use php_parser::ast::Node;
use php_parser::visitor::nsresolver::resolved_name;

use crate::classsignature::Collector;

use super::flow::{Atom, TypeMap};
use super::nodeutil::{identifier_name, text};
use super::{funccall, nativeclass, nativefunction};

/// Whether the node is a call that takes by reference a variable whose name matches.
pub fn takes_variable(
    call: &Node<'_>,
    signatures: Option<&Collector>,
    types: Option<&TypeMap>,
    matches: &dyn Fn(&str) -> bool,
) -> bool {
    let arguments = match call {
        Node::ExprMethodCall(call) => call.args.as_deref(),
        Node::ExprNullsafeMethodCall(call) => call.args.as_deref(),
        Node::ExprStaticCall(call) => call.args.as_deref(),
        Node::ExprNew(new) => new.args.as_deref(),
        Node::ExprFunctionCall(call) => call.args.as_deref(),
        _ => None,
    };
    arguments
        .unwrap_or_default()
        .iter()
        .enumerate()
        .any(|(position, argument)| {
            let Node::Argument(argument) = argument else {
                return false;
            };
            let Some(Node::ExprVariable(variable)) = &argument.expr else {
                return false;
            };
            identifier_name(variable.name.as_ref()).is_some_and(matches)
                && takes_by_reference(
                    call,
                    position,
                    identifier_name(argument.name.as_ref()),
                    signatures,
                    types,
                )
        })
}

/// Whether the call takes the argument at position, or the named one, by reference. A method of an object of an
/// unknown class counts when any method of its name does.
fn takes_by_reference(
    call: &Node<'_>,
    position: usize,
    named: Option<&str>,
    signatures: Option<&Collector>,
    types: Option<&TypeMap>,
) -> bool {
    let of_class = |class_name: &str, method_name: &str| {
        let declared = signatures.and_then(|signatures| signatures.method(class_name, method_name));
        if let Some(declared) = declared {
            let parameters = declared.params.iter();
            return Some(is_by_reference(
                parameters.map(|param| (param.name.as_str(), param.by_reference, param.variadic)),
                position,
                named,
            ));
        }
        nativeclass::lookup_method(class_name, method_name).map(|declared| {
            let parameters = declared.params.iter();
            is_by_reference(
                parameters.map(|param| (param.name, param.by_reference, param.variadic)),
                position,
                named,
            )
        })
    };
    let of_any_class = |method_name: &str| {
        let position = named.is_none().then_some(position);
        nativeclass::any_method_takes_by_reference(method_name, position)
            || signatures.is_some_and(|signatures| signatures.any_method_takes_by_reference(method_name, position))
    };
    let of_object = |object: Option<&Node<'_>>, method: Option<&Node<'_>>| {
        let Some(method_name) = identifier_name(method) else {
            return false;
        };
        object_class(object, types)
            .and_then(|class_name| of_class(&class_name, method_name))
            .unwrap_or_else(|| of_any_class(method_name))
    };
    match call {
        Node::ExprMethodCall(call) => of_object(call.var.as_ref(), call.method.as_ref()),
        Node::ExprNullsafeMethodCall(call) => of_object(call.var.as_ref(), call.method.as_ref()),
        Node::ExprStaticCall(call) => identifier_name(call.call.as_ref()).is_some_and(|method_name| {
            call.class
                .as_ref()
                .and_then(resolved_name)
                .and_then(|class_name| of_class(class_name, method_name))
                .unwrap_or_else(|| of_any_class(method_name))
        }),
        Node::ExprNew(new) => new
            .class
            .as_ref()
            .and_then(resolved_name)
            .and_then(|class_name| of_class(class_name, "__construct"))
            .unwrap_or_default(),
        Node::ExprFunctionCall(call) => {
            let declared = signatures
                .zip(call.function.as_ref())
                .and_then(|(signatures, name)| signatures.called_function(name));
            if let Some(declared) = declared {
                let parameters = declared.params.iter();
                return is_by_reference(
                    parameters.map(|param| (param.name.as_str(), param.by_reference, param.variadic)),
                    position,
                    named,
                );
            }
            funccall::single_name_part(call.function.as_ref())
                .and_then(|part| nativefunction::parameters(text(part.value)))
                .is_some_and(|parameters| {
                    let parameters = parameters.iter();
                    is_by_reference(
                        parameters.map(|param| (param.name, param.by_reference, param.variadic)),
                        position,
                        named,
                    )
                })
        }
        _ => false,
    }
}

/// The one class of an object, null and false left out.
fn object_class(object: Option<&Node<'_>>, types: Option<&TypeMap>) -> Option<String> {
    let mut classes = types?.get(object?)?.atoms().iter().filter_map(|atom| match atom {
        Atom::Class(name) => Some(name.to_string()),
        _ => None,
    });
    classes.next().filter(|_| classes.next().is_none())
}

/// Whether the parameter at position, or the named one, of name, by-reference and variadic flag is by reference.
fn is_by_reference<'p>(
    mut parameters: impl Iterator<Item = (&'p str, bool, bool)>,
    position: usize,
    named: Option<&str>,
) -> bool {
    match named {
        Some(named) => parameters.any(|(name, by_reference, _)| by_reference && name.trim_start_matches('$') == named),
        None => parameters.enumerate().any(|(index, (_, by_reference, variadic))| {
            by_reference && (index == position || (variadic && index < position))
        }),
    }
}
