//! Reads the `service()` and `ref()` references of a PHP config, and the class a service is set with.

use std::collections::HashMap;

use php_parser::ast::Node;

use super::argumentvalue::{class_constant_class, positional_argument, string_or_class_value};
use super::configclosure::ConfigClosure;
use crate::rule::internal::doctrine::node_address;
use crate::rule::internal::funcname;

pub const SERVICE_FUNCTION: &str = "Symfony\\Component\\DependencyInjection\\Loader\\Configurator\\service";
pub const REF_FUNCTION: &str = "Symfony\\Component\\DependencyInjection\\Loader\\Configurator\\ref";

/// Names every function call of the file, by node address, the way Rector does: the target of a `use function`
/// import, otherwise the name as written.
pub fn function_names(root: &Node<'_>) -> HashMap<usize, String> {
    let mut names = HashMap::new();
    funcname::calls(root, &mut |call, name| {
        let address = std::ptr::from_ref(&call.attributes) as usize;
        names.insert(address, name.strip_prefix('\\').unwrap_or(&name).to_string());
    });
    names
}

/// The id a `service('id')` or `ref('id')` call of one of the given functions refers to.
pub fn service_reference(
    expr: &Node<'_>,
    function_names: &HashMap<usize, String>,
    functions: &[&str],
) -> Option<String> {
    let Node::ExprFunctionCall(call) = expr else {
        return None;
    };
    let name = function_names.get(&node_address(expr))?;
    if !functions.iter().any(|function| name.eq_ignore_ascii_case(function)) {
        return None;
    }
    let argument = positional_argument(call.args.as_deref().unwrap_or_default(), 0)?;
    string_or_class_value(argument.expr.as_ref()?)
}

impl ConfigClosure<'_, '_> {
    /// The class of the `$services->set(...)` call a ServiceConfigurator chain starts from: its first `Name::class`
    /// argument.
    pub fn service_class(&self, expr: &Node<'_>) -> Option<String> {
        let mut expr = expr;
        loop {
            let Node::ExprMethodCall(call) = expr else {
                return None;
            };
            if !self.is_service_set(expr) {
                expr = call.var.as_ref()?;
                continue;
            }
            for argument in call.args.iter().flatten() {
                let Node::Argument(argument) = argument else {
                    return None;
                };
                if argument.variadic_tkn.is_some() {
                    return None;
                }
                if let Some(Node::ExprClassConstFetch(fetch)) = argument.expr.as_ref() {
                    return class_constant_class(fetch);
                }
            }
            return None;
        }
    }
}
