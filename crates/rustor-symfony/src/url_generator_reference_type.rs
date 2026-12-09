//! Replaces the legacy reference type of UrlGeneratorInterface::generate() with its constant - port of
//! rector-symfony's UrlGeneratorReferenceTypeRector.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::funccall::is_constant;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::symfony::{
    class_constant, is_identifier, positional_argument, positional_argument_mut, replace_expr, string_or_class_value,
};

const URL_GENERATOR_INTERFACE: &str = "Symfony\\Component\\Routing\\Generator\\UrlGeneratorInterface";

/// Rewrites the third `generate()` argument - true, false, 'relative' or 'network' - to the matching
/// UrlGeneratorInterface constant, on a receiver proven to be a UrlGeneratorInterface.
#[derive(Default)]
pub struct UrlGeneratorReferenceType {
    class_registry: Option<Arc<Registry>>,
}

impl UrlGeneratorReferenceType {
    /// Also matches implementations declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        UrlGeneratorReferenceType {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for UrlGeneratorReferenceType {
    fn name(&self) -> &'static str {
        "url-generator-reference-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changes: HashMap<usize, &'static str> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                if !is_identifier(call.method.as_ref(), "generate") {
                    return;
                }
                let Some(argument) = positional_argument(call.args.as_deref().unwrap_or_default(), 2) else {
                    return;
                };
                let Some(constant) = argument.expr.as_ref().and_then(reference_type_constant) else {
                    return;
                };
                let is_generator = call.var.as_ref().is_some_and(|var| {
                    resolver
                        .object_types(var, scope)
                        .is_some_and(|types| resolver.all_subtypes(&types, URL_GENERATOR_INTERFACE))
                });
                if is_generator {
                    changes.insert(node_address(node), constant);
                }
            });
        }
        if changes.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Some(constant) = changes.get(&node_address(node)).copied() else {
                return true;
            };
            if let Node::ExprMethodCall(call) = node
                && let Some(argument) = call
                    .args
                    .as_mut()
                    .and_then(|arguments| positional_argument_mut(arguments, 2))
            {
                replace_expr(
                    arena,
                    argument,
                    class_constant(arena, URL_GENERATOR_INTERFACE, constant),
                );
                changed = true;
            }
            true
        });
        changed
    }
}

/// The constant replacing a legacy reference type.
fn reference_type_constant(expr: &Node<'_>) -> Option<&'static str> {
    if is_constant(expr, "true") {
        return Some("ABSOLUTE_URL");
    }
    if is_constant(expr, "false") {
        return Some("ABSOLUTE_PATH");
    }
    if !matches!(expr, Node::ScalarString(_)) {
        return None;
    }
    match string_or_class_value(expr).as_deref() {
        Some("relative") => Some("RELATIVE_PATH"),
        Some("network") => Some("NETWORK_PATH"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::UrlGeneratorReferenceType;
    use rustor_base::testing::assert_rule;

    #[test]
    fn leaves_a_constant_untouched() {
        assert_rule(
            &UrlGeneratorReferenceType::default(),
            r#"<?php
use Symfony\Component\Routing\Generator\UrlGeneratorInterface;

function run(UrlGeneratorInterface $urlGenerator)
{
    return $urlGenerator->generate('homepage', [], UrlGeneratorInterface::ABSOLUTE_URL);
}"#,
            r#"<?php
use Symfony\Component\Routing\Generator\UrlGeneratorInterface;

function run(UrlGeneratorInterface $urlGenerator)
{
    return $urlGenerator->generate('homepage', [], UrlGeneratorInterface::ABSOLUTE_URL);
}"#,
        );
    }

    #[test]
    fn leaves_an_unknown_receiver_untouched() {
        assert_rule(
            &UrlGeneratorReferenceType::default(),
            r#"<?php
function run($urlGenerator)
{
    return $urlGenerator->generate('homepage', [], true);
}"#,
            r#"<?php
function run($urlGenerator)
{
    return $urlGenerator->generate('homepage', [], true);
}"#,
        );
    }
}
