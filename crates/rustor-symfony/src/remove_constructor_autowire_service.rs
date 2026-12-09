//! Drops a service argument autowiring already passes - port of rector-symfony's
//! RemoveConstructorAutowireServiceRector.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodewalk::{inspect, replace};
use rustor_base::rule::internal::symfony::{
    ConfigClosure, SERVICE_FUNCTION, function_names, is_identifier, positional_argument, service_reference,
    string_or_class_value,
};

/// Removes `->arg('$name', service(Type::class))` from a service definition in a config closure with
/// `$services->defaults()->autowire()`, when the service class constructor declares `Type $name`: autowiring passes
/// the same. The constructor is read from the scanned project; an unknown class is left alone.
#[derive(Default)]
pub struct RemoveConstructorAutowireService {
    collector: Option<Arc<Collector>>,
}

impl RemoveConstructorAutowireService {
    /// Reads constructors declared anywhere in the project.
    pub fn with_collector(collector: Arc<Collector>) -> Self {
        RemoveConstructorAutowireService {
            collector: Some(collector),
        }
    }
}

impl Rule for RemoveConstructorAutowireService {
    fn name(&self) -> &'static str {
        "remove-constructor-autowire-service"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, _context: &FileContext<'a>) -> bool {
        let mut removed = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let own_collector;
            let collector = match self.collector.as_deref() {
                Some(collector) => collector,
                None => {
                    let mut collector = Collector::new();
                    collector.collect(tree);
                    own_collector = collector;
                    &own_collector
                }
            };
            let mut names = None;
            inspect(tree, &mut |node| {
                let Some(config_closure) = ConfigClosure::new(node) else {
                    return true;
                };
                if !config_closure.has_defaults_configured("autowire") {
                    return true;
                }
                let names = names.get_or_insert_with(|| function_names(tree));
                config_closure.inspect(&mut |inner| {
                    if is_removable_arg(&config_closure, collector, names, inner) {
                        removed.insert(node_address(inner));
                    }
                    true
                });
                true
            });
        }
        if removed.is_empty() {
            return false;
        }
        replace(root, &mut |node| {
            if !removed.contains(&node_address(node)) {
                return None;
            }
            let Node::ExprMethodCall(call) = node else {
                return None;
            };
            call.var.take()
        });
        true
    }
}

fn is_removable_arg(
    config_closure: &ConfigClosure<'_, '_>,
    collector: &Collector,
    names: &std::collections::HashMap<usize, String>,
    node: &Node<'_>,
) -> bool {
    let Node::ExprMethodCall(call) = node else {
        return false;
    };
    let arguments = call.args.as_deref().unwrap_or_default();
    let Some(receiver) = call.var.as_ref() else {
        return false;
    };
    if arguments.len() != 2 || !is_identifier(call.method.as_ref(), "arg") || !config_closure.is_service(receiver) {
        return false;
    }
    let Some(service_class) = config_closure.service_class(receiver) else {
        return false;
    };
    let (Some(name_argument), Some(value_argument)) =
        (positional_argument(arguments, 0), positional_argument(arguments, 1))
    else {
        return false;
    };
    let Some(name_expr @ Node::ScalarString(_)) = name_argument.expr.as_ref() else {
        return false;
    };
    let Some(parameter_name) = string_or_class_value(name_expr) else {
        return false;
    };
    let Some(dependency) = value_argument
        .expr
        .as_ref()
        .and_then(|expr| service_reference(expr, names, &[SERVICE_FUNCTION]))
    else {
        return false;
    };
    constructor_parameter_class(collector, &service_class, parameter_name.trim_start_matches('$'))
        .is_some_and(|parameter_type| parameter_type == dependency)
}

/// The class a constructor parameter is declared with, when it is a single class type.
fn constructor_parameter_class(collector: &Collector, class_name: &str, parameter_name: &str) -> Option<String> {
    let constructor = collector.declared_method(class_name, "__construct")?;
    let parameter = constructor
        .params
        .iter()
        .find(|parameter| parameter.name == parameter_name)?;
    let source = &parameter.r#type.source;
    if source.contains(['|', '&', '?']) {
        return None;
    }
    source.strip_prefix('\\').map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::RemoveConstructorAutowireService;
    use rustor_base::testing::assert_rule;

    #[test]
    fn leaves_a_different_type_untouched() {
        let source = "<?php
use Symfony\\Component\\DependencyInjection\\Loader\\Configurator\\ContainerConfigurator;
use function Symfony\\Component\\DependencyInjection\\Loader\\Configurator\\service;

return static function (ContainerConfigurator $containerConfigurator): void {
    $services = $containerConfigurator->services();

    $services->defaults()->autowire();

    $services->set(SomeClass::class)
        ->arg('$someService', service(OtherService::class));
};

final class SomeClass
{
    public function __construct(private SomeService $someService)
    {
    }
}";
        assert_rule(&RemoveConstructorAutowireService::default(), source, source);
    }

    #[test]
    fn leaves_a_config_without_defaults_autowire_untouched() {
        let source = "<?php
use Symfony\\Component\\DependencyInjection\\Loader\\Configurator\\ContainerConfigurator;
use function Symfony\\Component\\DependencyInjection\\Loader\\Configurator\\service;

return static function (ContainerConfigurator $containerConfigurator): void {
    $services = $containerConfigurator->services();

    $services->set(SomeClass::class)
        ->arg('$someService', service(SomeService::class));
};

final class SomeClass
{
    public function __construct(private SomeService $someService)
    {
    }
}";
        assert_rule(&RemoveConstructorAutowireService::default(), source, source);
    }

    #[test]
    fn leaves_an_unknown_class_untouched() {
        let source = "<?php
use Symfony\\Component\\DependencyInjection\\Loader\\Configurator\\ContainerConfigurator;
use function Symfony\\Component\\DependencyInjection\\Loader\\Configurator\\service;

return static function (ContainerConfigurator $containerConfigurator): void {
    $services = $containerConfigurator->services();

    $services->defaults()->autowire();

    $services->set(UnknownClass::class)
        ->arg('$someService', service(SomeService::class));
};";
        assert_rule(&RemoveConstructorAutowireService::default(), source, source);
    }
}
