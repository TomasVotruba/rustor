//! Narrows the type of autowired constructor parameters only ever called one method on.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Arena, Node, Parameter, StmtClass, StmtClassMethod};
use php_parser::visitor::nsresolver::resolved_name;

use crate::rule::internal::doctrine::node_address;
use crate::rule::internal::nodeutil::{fully_qualified_name, identifier_name, name_text, text};
use crate::rule::internal::nodewalk::{inspect, inspect_mut, leading_token};

/// The type an autowired constructor parameter of a deprecated type narrows to, when method is the only method
/// called on it.
#[derive(Clone, Copy, Debug)]
pub struct NarrowedType {
    pub new_type: &'static str,
    pub method: &'static str,
}

/// Retypes each constructor parameter typed with a deprecated type of narrowed to its new type, when the parameter -
/// or the private promoted property it declares - is only ever the receiver of a call to its method.
pub fn narrow_autowired_parameters<'a>(arena: &'a Arena, root: &mut Node<'a>, narrowed: &[(&str, NarrowedType)]) {
    let mut retyped: HashMap<usize, &'static str> = HashMap::new();
    inspect(root, &mut |node| {
        let Node::StmtClass(class) = node else {
            return true;
        };
        let Some(constructor) = own_method(class, "__construct") else {
            return true;
        };
        for parameter_node in constructor.params.iter().flatten() {
            let Node::Parameter(parameter) = parameter_node else {
                continue;
            };
            let Some(type_name) = parameter.r#type.as_ref().and_then(resolved_name) else {
                continue;
            };
            let type_name = type_name.strip_prefix('\\').unwrap_or(type_name);
            let Some((_, narrowed_type)) = narrowed
                .iter()
                .find(|(deprecated, _)| type_name.eq_ignore_ascii_case(deprecated))
            else {
                continue;
            };
            if is_only_called_with(class, constructor, parameter, narrowed_type.method) {
                retyped.insert(node_address(parameter_node), narrowed_type.new_type);
            }
        }
        true
    });
    if retyped.is_empty() {
        return;
    }
    inspect_mut(root, &mut |node| {
        let address = node_address(node);
        if let Node::Parameter(parameter) = node
            && let Some(new_type) = retyped.get(&address)
        {
            let trivia = parameter
                .r#type
                .as_ref()
                .and_then(leading_token)
                .and_then(|leading| leading.free_floating);
            parameter.r#type = Some(fully_qualified_name(arena, new_type, trivia));
        }
        true
    });
}

/// Whether every read of the parameter in the constructor, and of its promoted property across the class, is the
/// receiver of a call to the method.
fn is_only_called_with(
    class: &StmtClass<'_>,
    constructor: &StmtClassMethod<'_>,
    parameter: &Parameter<'_>,
    method: &str,
) -> bool {
    // explicit wiring, e.g. #[Autowire] or #[Target]
    if parameter.attr_groups.as_ref().is_some_and(|groups| !groups.is_empty())
        || parameter.variadic_tkn.is_some()
        || parameter.ampersand_tkn.is_some()
    {
        return false;
    }
    let Some(parameter_name) = variable_name(parameter.var.as_ref()) else {
        return false;
    };
    let mut receivers = HashSet::new();
    let mut dynamic_access = false;
    for statement in class.stmts.iter().flatten() {
        inspect(statement, &mut |node| {
            match node {
                Node::ExprMethodCall(call)
                    if identifier_name(call.method.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case(method)) =>
                {
                    if let Some(receiver) = call.var.as_ref() {
                        receivers.insert(node_address(receiver));
                    }
                }
                Node::ExprPropertyFetch(fetch)
                    if identifier_name(fetch.prop.as_ref()).is_none() && is_this_variable(fetch.var.as_ref()) =>
                {
                    dynamic_access = true
                }
                Node::ExprVariable(variable) if identifier_name(variable.name.as_ref()).is_none() => {
                    dynamic_access = true
                }
                Node::ExprFunctionCall(call)
                    if call
                        .function
                        .as_ref()
                        .is_some_and(|function| reads_variables_by_name(&name_text(function))) =>
                {
                    dynamic_access = true
                }
                _ => {}
            }
            true
        });
    }
    if dynamic_access {
        return false;
    }

    let mut only_receivers = true;
    if let Some(body) = constructor.stmt.as_ref() {
        inspect(body, &mut |node| {
            if variable_name(Some(node)) == Some(parameter_name) && !receivers.contains(&node_address(node)) {
                only_receivers = false;
            }
            only_receivers
        });
    }
    if !only_receivers
        || parameter
            .modifiers
            .as_ref()
            .is_none_or(|modifiers| modifiers.is_empty())
    {
        return only_receivers;
    }

    // child classes or traits could use the promoted property in other ways
    if !has_modifier(parameter.modifiers.as_deref().unwrap_or_default(), "private") || uses_trait(class) {
        return false;
    }
    let property_name = parameter_name.strip_prefix('$').unwrap_or(parameter_name);
    for statement in class.stmts.iter().flatten() {
        inspect(statement, &mut |node| {
            match node {
                Node::ExprPropertyFetch(fetch)
                    if identifier_name(fetch.prop.as_ref()) == Some(property_name)
                        && is_this_variable(fetch.var.as_ref())
                        && !receivers.contains(&node_address(node)) =>
                {
                    only_receivers = false
                }
                Node::ExprNullsafePropertyFetch(fetch)
                    if identifier_name(fetch.prop.as_ref()) == Some(property_name)
                        && is_this_variable(fetch.var.as_ref()) =>
                {
                    only_receivers = false
                }
                _ => {}
            }
            only_receivers
        });
    }
    only_receivers
}

/// Whether the function reaches a variable or property by its name, past what a walk for its uses can see.
fn reads_variables_by_name(name: &str) -> bool {
    let name = name.rsplit('\\').next().unwrap_or(name);
    matches!(
        name.to_lowercase().as_str(),
        "compact" | "extract" | "get_defined_vars" | "get_object_vars" | "func_get_args" | "func_get_arg"
    )
}

/// The method the class itself declares under the name, in any casing.
pub(super) fn own_method<'t, 'a>(class: &'t StmtClass<'a>, name: &str) -> Option<&'t StmtClassMethod<'a>> {
    class.stmts.iter().flatten().find_map(|statement| match statement {
        Node::StmtClassMethod(method)
            if identifier_name(method.name.as_ref()).is_some_and(|own| own.eq_ignore_ascii_case(name)) =>
        {
            Some(&**method)
        }
        _ => None,
    })
}

/// The name, `$` included, of a variable node.
pub(super) fn variable_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    match node {
        Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()),
        _ => None,
    }
}

fn is_this_variable(node: Option<&Node<'_>>) -> bool {
    variable_name(node) == Some("$this")
}

fn has_modifier(modifiers: &[Node<'_>], name: &str) -> bool {
    modifiers
        .iter()
        .any(|modifier| matches!(modifier, Node::Identifier(identifier) if text(identifier.value).eq_ignore_ascii_case(name)))
}

fn uses_trait(class: &StmtClass<'_>) -> bool {
    class
        .stmts
        .iter()
        .flatten()
        .any(|statement| matches!(statement, Node::StmtTraitUse(_)))
}
