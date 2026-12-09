//! Drops the tags autoconfiguration adds on its own from a Symfony PHP config - port of rector-symfony's
//! ServiceTagsToDefaultsAutoconfigureRector.

use std::collections::{HashMap, HashSet};

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, replace};
use rustor_base::rule::internal::symfony::{
    ConfigClosure, add_defaults_call, is_identifier, positional_argument, string_or_class_value,
};

const AUTOCONFIGURABLE_TAGS: &[&str] = &[
    "twig.extension",
    "console.command",
    "kernel.event_subscriber",
    "monolog.logger",
    "security.voter",
];

/// Removes `->tag('console.command')` and the other autoconfigurable tags from a service definition, and adds
/// `$services->defaults()->autoconfigure()` when the closure has none. A tag with attributes is kept, and so is every
/// tag when there is no `$services = ...` to add the defaults after.
pub struct ServiceTagsToDefaultsAutoconfigure;

impl Rule for ServiceTagsToDefaultsAutoconfigure {
    fn name(&self) -> &'static str {
        "service-tags-to-defaults-autoconfigure"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        // closure address -> (tag call addresses, defaults already configured)
        let mut closures: HashMap<usize, (HashSet<usize>, bool)> = HashMap::new();
        inspect(root, &mut |node| {
            let Some(config_closure) = ConfigClosure::new(node) else {
                return true;
            };
            let mut tag_calls = HashSet::new();
            config_closure.inspect(&mut |inner| {
                let Node::ExprMethodCall(call) = inner else {
                    return true;
                };
                let arguments = call.args.as_deref().unwrap_or_default();
                if arguments.len() != 1
                    || !is_identifier(call.method.as_ref(), "tag")
                    || !call.var.as_ref().is_some_and(|var| config_closure.is_service(var))
                {
                    return true;
                }
                let Some(argument) = positional_argument(arguments, 0) else {
                    return true;
                };
                if argument
                    .expr
                    .as_ref()
                    .and_then(string_or_class_value)
                    .is_some_and(|tag| AUTOCONFIGURABLE_TAGS.contains(&tag.as_str()))
                {
                    tag_calls.insert(node_address(inner));
                }
                true
            });
            if !tag_calls.is_empty() {
                let configured = config_closure.has_defaults_configured("autoconfigure");
                closures.insert(node_address(node), (tag_calls, configured));
            }
            true
        });
        if closures.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Some((tag_calls, configured)) = closures.get(&node_address(node)) else {
                return true;
            };
            let Node::ExprClosure(closure) = node else {
                return true;
            };
            if !configured {
                if !add_defaults_call(arena, closure, "autoconfigure") {
                    return true;
                }
                changed = true;
            }
            for statement in closure.stmts.iter_mut().flatten() {
                replace(statement, &mut |inner| {
                    if !tag_calls.contains(&node_address(inner)) {
                        return None;
                    }
                    let Node::ExprMethodCall(call) = inner else {
                        return None;
                    };
                    let taken = call.var.take();
                    changed |= taken.is_some();
                    taken
                });
            }
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::ServiceTagsToDefaultsAutoconfigure;
    use rustor_base::testing::assert_rule;

    #[test]
    fn keeps_existing_defaults_autoconfigure() {
        assert_rule(
            &ServiceTagsToDefaultsAutoconfigure,
            r#"<?php
use App\Command\SomeCommand;
use Symfony\Component\DependencyInjection\Loader\Configurator\ContainerConfigurator;

return static function (ContainerConfigurator $containerConfigurator): void {
    $services = $containerConfigurator->services();

    $services->defaults()
         ->autoconfigure();

    $services->set(SomeCommand::class)
        ->tag('console.command');
};"#,
            r#"<?php
use App\Command\SomeCommand;
use Symfony\Component\DependencyInjection\Loader\Configurator\ContainerConfigurator;

return static function (ContainerConfigurator $containerConfigurator): void {
    $services = $containerConfigurator->services();

    $services->defaults()
         ->autoconfigure();

    $services->set(SomeCommand::class);
};"#,
        );
    }

    #[test]
    fn leaves_a_tag_with_attributes_untouched() {
        let source = r#"<?php
use Symfony\Component\DependencyInjection\Loader\Configurator\ContainerConfigurator;

return static function (ContainerConfigurator $containerConfigurator): void {
    $services = $containerConfigurator->services();

    $services->set('someclass')
        ->tag('monolog.logger', ['channel' => 'some_channel']);
};"#;
        assert_rule(&ServiceTagsToDefaultsAutoconfigure, source, source);
    }

    #[test]
    fn leaves_tags_without_a_services_variable_untouched() {
        let source = r#"<?php
use App\Command\SomeCommand;
use Symfony\Component\DependencyInjection\Loader\Configurator\ContainerConfigurator;

return static function (ContainerConfigurator $containerConfigurator): void {
    $containerConfigurator->services()->set(SomeCommand::class)
        ->tag('console.command');
};"#;
        assert_rule(&ServiceTagsToDefaultsAutoconfigure, source, source);
    }
}
