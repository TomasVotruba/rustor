//! Replaces the ContainerInterface alias, removed in Symfony 6, with the "service_container" id in a service()
//! config call.

use std::collections::HashSet;

use php_parser::ast::Node;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::funcname;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::symfony::{replace_expr, single_quoted_string};

const SERVICE_FUNCTION: &str = "Symfony\\Component\\DependencyInjection\\Loader\\Configurator\\service";

const CONTAINER_INTERFACES: &[&str] = &[
    "Psr\\Container\\ContainerInterface",
    "Symfony\\Component\\DependencyInjection\\ContainerInterface",
];

/// Turns `service(ContainerInterface::class)` into `service('service_container')`.
pub struct ContainerInterfaceServiceToServiceContainer;

impl Rule for ContainerInterfaceServiceToServiceContainer {
    fn name(&self) -> &'static str {
        "container-interface-service-to-service-container"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut calls = HashSet::new();
        funcname::calls(root, &mut |call, name| {
            let name = name.strip_prefix('\\').unwrap_or(&name);
            if !name.eq_ignore_ascii_case(SERVICE_FUNCTION) {
                return;
            }
            let Some(Node::Argument(argument)) = call.args.as_ref().and_then(|args| args.first()) else {
                return;
            };
            if argument.variadic_tkn.is_some() {
                return;
            }
            let is_container = argument.expr.as_ref().and_then(class_value).is_some_and(|value| {
                CONTAINER_INTERFACES
                    .iter()
                    .any(|class| value.eq_ignore_ascii_case(class))
            });
            if is_container {
                calls.insert(std::ptr::from_ref(&call.attributes) as usize);
            }
        });
        if calls.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            if !calls.contains(&node_address(node)) {
                return true;
            }
            let Node::ExprFunctionCall(call) = node else {
                return true;
            };
            if let Some(Node::Argument(argument)) = call.args.as_mut().and_then(|args| args.first_mut()) {
                argument.name = None;
                argument.colon_tkn = None;
                replace_expr(
                    context.arena,
                    argument,
                    single_quoted_string(context.arena, "service_container"),
                );
            }
            true
        });
        true
    }
}

/// The class a `Foo::class` fetch or a plain string names.
fn class_value(expr: &Node<'_>) -> Option<String> {
    match expr {
        Node::ExprClassConstFetch(fetch) => {
            if !identifier_name(fetch.r#const.as_ref())?.eq_ignore_ascii_case("class") {
                return None;
            }
            let resolved = resolved_name(fetch.class.as_ref()?)?;
            Some(resolved.strip_prefix('\\').unwrap_or(resolved).to_string())
        }
        Node::ScalarString(literal) => {
            let raw = text(literal.value);
            let bytes = raw.as_bytes();
            if bytes.len() < 2 || (bytes[0] != b'\'' && bytes[0] != b'"') || raw.contains('$') {
                return None;
            }
            Some(raw[1..raw.len() - 1].replace("\\\\", "\\"))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::ContainerInterfaceServiceToServiceContainer;
    use rustor_base::testing::assert_rule;

    #[test]
    fn replaces_the_psr_container_interface_with_service_container() {
        assert_rule(
            &ContainerInterfaceServiceToServiceContainer,
            r#"<?php
use Psr\Container\ContainerInterface;
use function Symfony\Component\DependencyInjection\Loader\Configurator\service;

return service(ContainerInterface::class);"#,
            r#"<?php
use Psr\Container\ContainerInterface;
use function Symfony\Component\DependencyInjection\Loader\Configurator\service;

return service('service_container');"#,
        );
    }

    #[test]
    fn replaces_the_symfony_container_interface_named_as_a_string() {
        assert_rule(
            &ContainerInterfaceServiceToServiceContainer,
            r#"<?php
use function Symfony\Component\DependencyInjection\Loader\Configurator\service;

return service('Symfony\Component\DependencyInjection\ContainerInterface');"#,
            r#"<?php
use function Symfony\Component\DependencyInjection\Loader\Configurator\service;

return service('service_container');"#,
        );
    }

    #[test]
    fn leaves_another_service_id_untouched() {
        assert_rule(
            &ContainerInterfaceServiceToServiceContainer,
            r#"<?php
use function Symfony\Component\DependencyInjection\Loader\Configurator\service;

return service('AnotherValue');"#,
            r#"<?php
use function Symfony\Component\DependencyInjection\Loader\Configurator\service;

return service('AnotherValue');"#,
        );
    }

    #[test]
    fn leaves_a_service_function_of_another_namespace_untouched() {
        assert_rule(
            &ContainerInterfaceServiceToServiceContainer,
            r#"<?php
use Psr\Container\ContainerInterface;

return service(ContainerInterface::class);"#,
            r#"<?php
use Psr\Container\ContainerInterface;

return service(ContainerInterface::class);"#,
        );
    }
}
