//! Passes `true` to `ContainerBuilder::compile()`.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Argument, IntoNode, Node, Vec};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::snippet;
use rustor_base::rule::internal::symfony::is_instance_of_across_assignments;

const CONTAINER_BUILDER: &str = "Symfony\\Component\\DependencyInjection\\ContainerBuilder";

/// Turns `$containerBuilder->compile()` into `->compile(true)`.
#[derive(Default)]
pub struct ContainerBuilderCompileEnvArgument {
    class_registry: Option<Arc<Registry>>,
}

impl ContainerBuilderCompileEnvArgument {
    /// Proves ContainerBuilder subclasses declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        ContainerBuilderCompileEnvArgument {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for ContainerBuilderCompileEnvArgument {
    fn name(&self) -> &'static str {
        "symfony-container-builder-compile-env-argument"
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
                if call.args.as_ref().map_or(0, |args| args.len()) == 1 {
                    return;
                }
                if !identifier_name(call.method.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("compile")) {
                    return;
                }
                if call.var.as_ref().is_some_and(|receiver| {
                    is_instance_of_across_assignments(&resolver, receiver, scope, &[CONTAINER_BUILDER])
                }) {
                    calls.insert(node_address(node));
                }
            });
        }
        if calls.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            if !calls.contains(&node_address(node)) {
                return true;
            }
            let Node::ExprMethodCall(call) = node else {
                return true;
            };
            let Some(true_constant) = snippet::parse_expression(arena, "true") else {
                return true;
            };
            let mut arguments = Vec::new_in(arena);
            arguments.push(
                Argument {
                    expr: Some(true_constant),
                    ..Default::default()
                }
                .node(arena),
            );
            call.args = Some(arguments);
            call.separator_tkns = None;
            true
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn passes_true_to_compile() {
        assert_rule(
            &ContainerBuilderCompileEnvArgument::default(),
            "<?php
function build()
{
    $containerBuilder = new \\Symfony\\Component\\DependencyInjection\\ContainerBuilder();
    $containerBuilder->compile();
}",
            "<?php
function build()
{
    $containerBuilder = new \\Symfony\\Component\\DependencyInjection\\ContainerBuilder();
    $containerBuilder->compile(true);
}",
        );
    }

    #[test]
    fn leaves_a_call_with_one_argument_untouched() {
        let source = "<?php
function build()
{
    $containerBuilder = new \\Symfony\\Component\\DependencyInjection\\ContainerBuilder();
    $containerBuilder->compile(false);
}";
        assert_rule(&ContainerBuilderCompileEnvArgument::default(), source, source);
    }

    #[test]
    fn leaves_compile_on_an_unknown_object_untouched() {
        let source = "<?php
function build($compiler)
{
    $compiler->compile();
}";
        assert_rule(&ContainerBuilderCompileEnvArgument::default(), source, source);
    }
}
