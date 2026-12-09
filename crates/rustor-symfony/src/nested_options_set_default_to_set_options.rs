//! Renames the OptionsResolver setDefault() call defining nested options, deprecated in Symfony 7.3, to setOptions().

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::Node;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::positional_arguments;
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::symfony::{is_identifier, is_instance_of, is_name, rename};

const OPTIONS_RESOLVER_CLASS: &str = "Symfony\\Component\\OptionsResolver\\OptionsResolver";

/// Turns `$resolver->setDefault('name', function (OptionsResolver $resolver) {...})` into
/// `$resolver->setOptions(...)`, on a receiver proven to be an OptionsResolver. A closure whose first parameter is not
/// typed as OptionsResolver defines a lazy option, not nested ones, and stays.
#[derive(Default)]
pub struct NestedOptionsSetDefaultToSetOptions {
    class_registry: Option<Arc<Registry>>,
}

impl NestedOptionsSetDefaultToSetOptions {
    /// Sees subclasses of the resolver among the scanned files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        NestedOptionsSetDefaultToSetOptions {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for NestedOptionsSetDefaultToSetOptions {
    fn name(&self) -> &'static str {
        "nested-options-set-default-to-set-options"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut calls = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                if !is_identifier(call.method.as_ref(), "setDefault") {
                    return;
                }
                let Some(arguments) = positional_arguments(call.args.as_deref().unwrap_or_default()) else {
                    return;
                };
                if arguments.len() != 2 || !arguments[1].expr.as_ref().is_some_and(is_nested_options_definition) {
                    return;
                }
                if call
                    .var
                    .as_ref()
                    .is_some_and(|receiver| is_instance_of(&resolver, receiver, scope, &[OPTIONS_RESOLVER_CLASS]))
                {
                    calls.insert(node_address(node));
                }
            });
        }
        if calls.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            if calls.contains(&node_address(node))
                && let Node::ExprMethodCall(call) = node
                && let Some(method) = call.method.as_mut()
            {
                rename(arena, method, "setOptions");
            }
            true
        });
        true
    }
}

/// Reports a closure or arrow function whose first parameter is typed as OptionsResolver.
fn is_nested_options_definition(expr: &Node<'_>) -> bool {
    let parameters = match expr {
        Node::ExprClosure(function) => function.params.as_deref(),
        Node::ExprArrowFunction(function) => function.params.as_deref(),
        _ => return false,
    };
    let Some(Node::Parameter(parameter)) = parameters.unwrap_or_default().first() else {
        return false;
    };
    parameter
        .r#type
        .as_ref()
        .and_then(resolved_name)
        .is_some_and(|name| is_name(name, OPTIONS_RESOLVER_CLASS))
}

#[cfg(test)]
mod tests {
    use super::NestedOptionsSetDefaultToSetOptions;
    use rustor_base::testing::assert_rule;

    #[test]
    fn renames_setdefault_defining_nested_options() {
        assert_rule(
            &NestedOptionsSetDefaultToSetOptions::default(),
            "<?php
use Symfony\\Component\\OptionsResolver\\Options;
use Symfony\\Component\\OptionsResolver\\OptionsResolver;
function configureOptions(OptionsResolver $resolver): void
{
    $resolver->setDefault('encryption', function (OptionsResolver $resolver) {
        $resolver->setDefault('type', 'aes');
    });
    $resolver->setDefault('database', function (OptionsResolver $resolver, Options $parent) {
    });
    $resolver->setDefault('cache', fn (OptionsResolver $resolver) => $resolver->setDefault('ttl', 60));
}",
            "<?php
use Symfony\\Component\\OptionsResolver\\Options;
use Symfony\\Component\\OptionsResolver\\OptionsResolver;
function configureOptions(OptionsResolver $resolver): void
{
    $resolver->setOptions('encryption', function (OptionsResolver $resolver) {
        $resolver->setDefault('type', 'aes');
    });
    $resolver->setOptions('database', function (OptionsResolver $resolver, Options $parent) {
    });
    $resolver->setOptions('cache', fn (OptionsResolver $resolver) => $resolver->setDefault('ttl', 60));
}",
        );
    }

    #[test]
    fn leaves_plain_and_lazy_defaults_untouched() {
        let source = "<?php
use Symfony\\Component\\OptionsResolver\\Options;
use Symfony\\Component\\OptionsResolver\\OptionsResolver;
function configureOptions(OptionsResolver $resolver): void
{
    $resolver->setDefault('port', 25);
    $resolver->setDefault('host', function (Options $options) {
        return 'localhost';
    });
    $resolver->setDefault('encryption', function ($resolver) {
        return null;
    });
    $closure = function (OptionsResolver $resolver) {
    };
    $resolver->setDefault('database', $closure);
}";
        assert_rule(&NestedOptionsSetDefaultToSetOptions::default(), source, source);
    }

    #[test]
    fn leaves_a_receiver_of_another_type_untouched() {
        let source = "<?php
use Symfony\\Component\\OptionsResolver\\OptionsResolver;
function run(SomeConfig $someConfig)
{
    return $someConfig->setDefault('encryption', function (OptionsResolver $resolver) {
    });
}";
        assert_rule(&NestedOptionsSetDefaultToSetOptions::default(), source, source);
    }
}
