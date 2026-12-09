//! Drops a service name that repeats its type in a Symfony PHP config - port of rector-symfony's
//! MergeServiceNameTypeRector.

use std::collections::HashSet;

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::symfony::{ConfigClosure, positional_argument, string_or_class_value};

/// Turns `$services->set(SomeType::class, SomeType::class)` into `$services->set(SomeType::class)`; the name may also
/// be the class as a string.
pub struct MergeServiceNameType;

impl Rule for MergeServiceNameType {
    fn name(&self) -> &'static str {
        "merge-service-name-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, _context: &FileContext<'a>) -> bool {
        let mut calls: HashSet<usize> = HashSet::new();
        inspect(root, &mut |node| {
            let Some(config_closure) = ConfigClosure::new(node) else {
                return true;
            };
            config_closure.inspect(&mut |inner| {
                let Node::ExprMethodCall(call) = inner else {
                    return true;
                };
                let arguments = call.args.as_deref().unwrap_or_default();
                if arguments.len() != 2 || !config_closure.is_service_set(inner) {
                    return true;
                }
                let (Some(name), Some(service_type)) =
                    (positional_argument(arguments, 0), positional_argument(arguments, 1))
                else {
                    return true;
                };
                let name_value = name.expr.as_ref().and_then(string_or_class_value);
                let type_value = service_type.expr.as_ref().and_then(string_or_class_value);
                if name_value.is_some() && name_value == type_value {
                    calls.insert(node_address(inner));
                }
                true
            });
            true
        });
        if calls.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            if !calls.contains(&node_address(node)) {
                return true;
            }
            if let Node::ExprMethodCall(call) = node {
                if let Some(arguments) = call.args.as_mut() {
                    arguments.truncate(1);
                }
                call.separator_tkns = None;
            }
            true
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::MergeServiceNameType;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&MergeServiceNameType, source, expected);
    }

    #[test]
    fn leaves_a_different_name_untouched() {
        check(
            r#"<?php
use App\SomeClass;
use Symfony\Component\DependencyInjection\Loader\Configurator\ContainerConfigurator;

return static function (ContainerConfigurator $containerConfigurator): void {
    $services = $containerConfigurator->services();

    $services->set(SomeClass::class, 'SomeClass');
};"#,
            r#"<?php
use App\SomeClass;
use Symfony\Component\DependencyInjection\Loader\Configurator\ContainerConfigurator;

return static function (ContainerConfigurator $containerConfigurator): void {
    $services = $containerConfigurator->services();

    $services->set(SomeClass::class, 'SomeClass');
};"#,
        );
    }

    #[test]
    fn leaves_a_closure_that_is_no_config_untouched() {
        check(
            r#"<?php
use App\SomeClass;

return static function ($containerConfigurator): void {
    $services = $containerConfigurator->services();

    $services->set(SomeClass::class, SomeClass::class);
};"#,
            r#"<?php
use App\SomeClass;

return static function ($containerConfigurator): void {
    $services = $containerConfigurator->services();

    $services->set(SomeClass::class, SomeClass::class);
};"#,
        );
    }
}
