//! Reads Symfony PHP config closures: which variables hold the ServicesConfigurator and which expressions configure
//! a service.

use std::collections::HashMap;

use php_parser::ast::{ExprClosure, Node};

use super::autowirednarrow::variable_name;
use super::name::{is_class_name, is_identifier};
use super::objecttype::statements_assigned_values;
use crate::rule::internal::nodeutil::identifier_name;
use crate::rule::internal::nodewalk::inspect;

const CONTAINER_CONFIGURATOR: &str =
    "Symfony\\Component\\DependencyInjection\\Loader\\Configurator\\ContainerConfigurator";

/// The ServiceConfigurator methods that return the configurator itself, so a chain of them still configures the
/// same service.
const SERVICE_CONFIGURATOR_METHODS: &[&str] = &[
    "abstract",
    "arg",
    "args",
    "autoconfigure",
    "autowire",
    "bind",
    "call",
    "class",
    "configurator",
    "decorate",
    "deprecate",
    "factory",
    "file",
    "lazy",
    "parent",
    "private",
    "property",
    "public",
    "share",
    "shared",
    "synthetic",
    "tag",
];

/// A Symfony PHP config closure, `static function (ContainerConfigurator $containerConfigurator)`, with the
/// variables that provably hold its ServicesConfigurator.
pub struct ConfigClosure<'t, 'a> {
    pub closure: &'t ExprClosure<'a>,
    /// The parameter name, `$` included; empty when the parameter is reassigned.
    parameter: String,
    services_variables: HashMap<String, bool>,
}

impl<'t, 'a> ConfigClosure<'t, 'a> {
    /// Matches a closure taking exactly one parameter typed by ContainerConfigurator, as rector-symfony's
    /// SymfonyPhpClosureDetector does.
    pub fn new(node: &'t Node<'a>) -> Option<Self> {
        let Node::ExprClosure(closure) = node else {
            return None;
        };
        let [Node::Parameter(parameter)] = closure.params.as_deref().unwrap_or_default() else {
            return None;
        };
        if !parameter
            .r#type
            .as_ref()
            .is_some_and(|type_node| is_class_name(type_node, CONTAINER_CONFIGURATOR))
        {
            return None;
        }
        let parameter_name = variable_name(parameter.var.as_ref())?;
        if parameter.ampersand_tkn.is_some() || parameter.variadic_tkn.is_some() {
            return None;
        }
        let mut config_closure = ConfigClosure {
            closure,
            parameter: parameter_name.to_string(),
            services_variables: HashMap::new(),
        };
        let (values, written) = config_closure.assigned_values(parameter_name);
        if written || !values.is_empty() {
            config_closure.parameter.clear();
        }
        config_closure.collect_services_variables();
        Some(config_closure)
    }

    /// Records each variable whose every write is a plain assignment of `$containerConfigurator->services()`.
    fn collect_services_variables(&mut self) {
        let mut candidates = Vec::new();
        self.inspect(&mut |node| {
            if let Node::ExprAssign(assign) = node
                && let Some(name) = variable_name(assign.var.as_ref())
                && !candidates.contains(&name)
            {
                candidates.push(name);
            }
            true
        });
        for name in candidates {
            let (values, written) = self.assigned_values(name);
            if written || values.is_empty() {
                continue;
            }
            let every = values.iter().all(|value| self.is_services_call(value));
            self.services_variables.insert(name.to_string(), every);
        }
    }

    fn assigned_values(&self, name: &str) -> (Vec<&'t Node<'a>>, bool) {
        let (values, written) = statements_assigned_values(self.closure.stmts.as_deref().unwrap_or_default(), name);
        if written {
            return (Vec::new(), true);
        }
        (values, false)
    }

    /// Walks the closure body, staying out of nested functions, closures and classes, which have their own
    /// variables.
    pub fn inspect(&self, visit: &mut dyn FnMut(&'t Node<'a>) -> bool) {
        for statement in self.closure.stmts.iter().flatten() {
            inspect(statement, &mut |node| {
                if matches!(node, Node::ExprClosure(_) | Node::StmtFunction(_) | Node::StmtClass(_)) {
                    return false;
                }
                visit(node)
            });
        }
    }

    /// Whether an expression holds the ServicesConfigurator: `$containerConfigurator->services()` or a variable
    /// assigned only that.
    pub fn is_services(&self, expr: &Node<'_>) -> bool {
        if let Some(name) = variable_name(Some(expr)) {
            return self.services_variables.get(name).copied().unwrap_or(false);
        }
        self.is_services_call(expr)
    }

    fn is_services_call(&self, expr: &Node<'_>) -> bool {
        let Node::ExprMethodCall(call) = expr else {
            return false;
        };
        if !is_identifier(call.method.as_ref(), "services")
            || call.args.as_ref().is_some_and(|args| !args.is_empty())
            || self.parameter.is_empty()
        {
            return false;
        }
        variable_name(call.var.as_ref()) == Some(self.parameter.as_str())
    }

    /// Whether the expression is `$services->set(...)`.
    pub fn is_service_set(&self, expr: &Node<'_>) -> bool {
        matches!(expr, Node::ExprMethodCall(call)
            if is_identifier(call.method.as_ref(), "set")
                && call.var.as_ref().is_some_and(|receiver| self.is_services(receiver)))
    }

    /// Whether an expression holds a ServiceConfigurator: a `$services->set(...)` followed by any chain of its
    /// fluent setters.
    pub fn is_service(&self, expr: &Node<'_>) -> bool {
        let mut expr = expr;
        loop {
            let Node::ExprMethodCall(call) = expr else {
                return false;
            };
            if self.is_service_set(expr) {
                return true;
            }
            let Some(name) = identifier_name(call.method.as_ref()) else {
                return false;
            };
            if !SERVICE_CONFIGURATOR_METHODS.contains(&name.to_lowercase().as_str()) {
                return false;
            }
            let Some(receiver) = call.var.as_ref() else {
                return false;
            };
            expr = receiver;
        }
    }

    /// Whether a `->method_name()` call's receiver chain holds a `->defaults()` call, such as
    /// `$services->defaults()->autowire()`.
    pub fn has_defaults_configured(&self, method_name: &str) -> bool {
        let mut found = false;
        for statement in self.closure.stmts.iter().flatten() {
            inspect(statement, &mut |node| {
                if found {
                    return false;
                }
                let Node::ExprMethodCall(call) = node else {
                    return true;
                };
                if !is_identifier(call.method.as_ref(), method_name) {
                    return true;
                }
                inspect(node, &mut |inner| {
                    if let Node::ExprMethodCall(inner_call) = inner
                        && is_identifier(inner_call.method.as_ref(), "defaults")
                    {
                        found = true;
                    }
                    !found
                });
                !found
            });
        }
        found
    }
}
