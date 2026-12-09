//! Turns order-dependent service args() into named arg() calls - port of rector-symfony's
//! ServiceArgsToServiceNamedArgRector.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{ExprMethodCall, Node};

use rustor_base::classsignature::{Collector, Method};
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::carboncall::method_call;
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodewalk::{inspect, replace};
use rustor_base::rule::internal::symfony::{
    ConfigClosure, REF_FUNCTION, SERVICE_FUNCTION, function_names, is_identifier, positional_argument,
    positional_argument_mut, service_reference, single_quoted_string,
};

/// One `arg()` call to build: the parameter name and where its value sits, argument then array item.
struct NamedArg {
    parameter: String,
    argument: usize,
    item: usize,
}

/// Rewrites `$services->set(SomeClass::class)->args(['value'])` to `->arg('$someCtorParameter', 'value')`, naming
/// each value by the constructor parameter at its position; a `service('request_stack')` value is dropped, as
/// autowiring passes it. The constructor is read from the scanned project, its parents included; an unknown class is
/// left alone.
#[derive(Default)]
pub struct ServiceArgsToServiceNamedArg {
    collector: Option<Arc<Collector>>,
}

impl ServiceArgsToServiceNamedArg {
    /// Reads constructors declared anywhere in the project.
    pub fn with_collector(collector: Arc<Collector>) -> Self {
        ServiceArgsToServiceNamedArg {
            collector: Some(collector),
        }
    }
}

impl Rule for ServiceArgsToServiceNamedArg {
    fn name(&self) -> &'static str {
        "service-args-to-service-named-arg"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut plans: HashMap<usize, Vec<NamedArg>> = HashMap::new();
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
            let mut names: Option<HashMap<usize, String>> = None;
            inspect(tree, &mut |node| {
                let Some(config_closure) = ConfigClosure::new(node) else {
                    return true;
                };
                let names = names.get_or_insert_with(|| function_names(tree));
                config_closure.inspect(&mut |inner| {
                    let Node::ExprMethodCall(call) = inner else {
                        return true;
                    };
                    let Some(receiver) = call.var.as_ref() else {
                        return true;
                    };
                    if !is_identifier(call.method.as_ref(), "args") || !config_closure.is_service(receiver) {
                        return true;
                    }
                    let Some(service_class) = config_closure.service_class(receiver) else {
                        return true;
                    };
                    let Some(constructor) = collector.declared_method(&service_class, "__construct") else {
                        return true;
                    };
                    if constructor.params.is_empty() {
                        return true;
                    }
                    if let Some(plan) = named_args(call, constructor, names) {
                        plans.insert(node_address(inner), plan);
                    }
                    true
                });
                true
            });
        }
        if plans.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        replace(root, &mut |node| {
            let plan = plans.remove(&node_address(node))?;
            let Node::ExprMethodCall(call) = node else {
                return None;
            };
            let mut chain = call.var.take()?;
            changed = true;
            let arguments = call.args.as_deref_mut().unwrap_or_default();
            for named in plan {
                let value = positional_argument_mut(arguments, named.argument)
                    .and_then(|argument| match argument.expr.as_mut() {
                        Some(Node::ExprArray(array)) => array.items.as_deref_mut()?.get_mut(named.item),
                        _ => None,
                    })
                    .and_then(|item| match item {
                        Node::ExprArrayItem(item) => item.val.take(),
                        _ => None,
                    })?;
                let name = single_quoted_string(arena, &format!("${}", named.parameter));
                chain = method_call(arena, chain, "arg", vec![name, value]);
            }
            Some(chain)
        });
        changed
    }
}

/// Plans the arg() chain replacing an args() call; None when an argument cannot be named.
fn named_args(
    call: &ExprMethodCall<'_>,
    constructor: &Method,
    names: &HashMap<usize, String>,
) -> Option<Vec<NamedArg>> {
    let arguments = call.args.as_deref().unwrap_or_default();
    let mut plan = Vec::new();
    let mut chained = false;
    for index in 0..arguments.len() {
        let argument = positional_argument(arguments, index)?;
        let Some(Node::ExprArray(array)) = argument.expr.as_ref() else {
            return None;
        };
        for (item_index, item) in array.items.iter().flatten().enumerate() {
            let Node::ExprArrayItem(item) = item else {
                continue;
            };
            let Some(value) = item.val.as_ref() else {
                continue;
            };
            if item.ellipsis_tkn.is_some() || item.ampersand_tkn.is_some() {
                return None;
            }
            if service_reference(value, names, &[SERVICE_FUNCTION, REF_FUNCTION]).as_deref() == Some("request_stack") {
                chained = true;
                continue;
            }
            let position = match item.key.as_ref() {
                None => item_index,
                Some(Node::ScalarLnumber(number)) => {
                    let text = std::str::from_utf8(number.value.unwrap_or_default()).ok()?;
                    let parsed: i64 = text.parse().ok()?;
                    usize::try_from(parsed).ok()?
                }
                Some(_) => return None,
            };
            let parameter = constructor.params.get(position)?;
            chained = true;
            plan.push(NamedArg {
                parameter: parameter.name.clone(),
                argument: index,
                item: item_index,
            });
        }
    }
    chained.then_some(plan)
}

#[cfg(test)]
mod tests {
    use super::ServiceArgsToServiceNamedArg;
    use rustor_base::testing::assert_rule;

    #[test]
    fn names_a_keyed_argument_and_drops_the_request_stack() {
        assert_rule(
            &ServiceArgsToServiceNamedArg::default(),
            r#"<?php
use Symfony\Component\DependencyInjection\Loader\Configurator\ContainerConfigurator;
use function Symfony\Component\DependencyInjection\Loader\Configurator\service;

return static function (ContainerConfigurator $containerConfigurator): void {
    $services = $containerConfigurator->services();

    $services->set(SomeClass::class)
        ->args([service('request_stack'), 1 => 'second']);
};

final class SomeClass
{
    public function __construct($requestStack, $anotherCtorParameter)
    {
    }
}"#,
            r#"<?php
use Symfony\Component\DependencyInjection\Loader\Configurator\ContainerConfigurator;
use function Symfony\Component\DependencyInjection\Loader\Configurator\service;

return static function (ContainerConfigurator $containerConfigurator): void {
    $services = $containerConfigurator->services();

    $services->set(SomeClass::class)->arg('$anotherCtorParameter', 'second');
};

final class SomeClass
{
    public function __construct($requestStack, $anotherCtorParameter)
    {
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_string_service_name_untouched() {
        let source = r#"<?php
use Symfony\Component\DependencyInjection\Loader\Configurator\ContainerConfigurator;

return static function (ContainerConfigurator $containerConfigurator): void {
    $services = $containerConfigurator->services();

    $services->set('some_string')
        ->args(['some_value']);
};"#;
        assert_rule(&ServiceArgsToServiceNamedArg::default(), source, source);
    }

    #[test]
    fn leaves_a_class_without_constructor_untouched() {
        let source = r#"<?php
use Symfony\Component\DependencyInjection\Loader\Configurator\ContainerConfigurator;

return static function (ContainerConfigurator $containerConfigurator): void {
    $services = $containerConfigurator->services();

    $services->set(SomeClass::class)
        ->args(['some_value']);
};

final class SomeClass
{
}"#;
        assert_rule(&ServiceArgsToServiceNamedArg::default(), source, source);
    }
}
