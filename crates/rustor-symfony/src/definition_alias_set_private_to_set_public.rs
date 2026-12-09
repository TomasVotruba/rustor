//! Replaces the setPrivate() of service definitions and aliases Symfony 5.2 deprecated with setPublic().

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Arena, Node};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::funccall::negated;
use rustor_base::rule::internal::nodeutil::{identifier_name, move_leading_trivia};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::precedence;
use rustor_base::rule::internal::snippet::parse_expression;
use rustor_base::rule::internal::symfony::{bool_constant, is_instance_of, rename};

const DEFINITION_CLASSES: &[&str] = &[
    "Symfony\\Component\\DependencyInjection\\Alias",
    "Symfony\\Component\\DependencyInjection\\Definition",
];

/// Turns `$definition->setPrivate($value)` into `$definition->setPublic(!$value)`, flipping a true/false literal
/// instead of negating it. Only a receiver proven a Definition or an Alias changes.
#[derive(Default)]
pub struct DefinitionAliasSetPrivateToSetPublic {
    class_registry: Option<Arc<Registry>>,
}

impl DefinitionAliasSetPrivateToSetPublic {
    /// Proves receivers through project classes.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        DefinitionAliasSetPrivateToSetPublic {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for DefinitionAliasSetPrivateToSetPublic {
    fn name(&self) -> &'static str {
        "definition-alias-set-private-to-set-public"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut calls = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                let arguments = call.args.as_deref().unwrap_or_default();
                if arguments.len() != 1
                    || !identifier_name(call.method.as_ref())
                        .is_some_and(|name| name.eq_ignore_ascii_case("setPrivate"))
                {
                    return;
                }
                let Node::Argument(argument) = &arguments[0] else {
                    return;
                };
                if argument.expr.is_none() || argument.variadic_tkn.is_some() {
                    return;
                }
                if call
                    .var
                    .as_ref()
                    .is_some_and(|var| is_instance_of(&resolver, var, scope, DEFINITION_CLASSES))
                {
                    calls.insert(node_address(node));
                }
            });
        }
        if calls.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if !calls.contains(&node_address(node)) {
                return true;
            }
            let Node::ExprMethodCall(call) = node else {
                return true;
            };
            let Some(method @ Node::Identifier(_)) = call.method.as_mut() else {
                return true;
            };
            let Some(Node::Argument(argument)) = call.args.as_mut().and_then(|args| args.first_mut()) else {
                return true;
            };
            let Some(expr) = argument.expr.take() else {
                return true;
            };
            match negate(arena, expr) {
                Ok(flipped) => {
                    rename(arena, method, "setPublic");
                    argument.expr = Some(flipped);
                    changed = true;
                }
                Err(expr) => argument.expr = Some(expr),
            }
            true
        });
        changed
    }
}

/// The negation of expr, or expr back when it cannot be negated.
fn negate<'a>(arena: &'a Arena, expr: Node<'a>) -> Result<Node<'a>, Node<'a>> {
    if let Some(value) = bool_constant(&expr) {
        let Some(mut flipped) = parse_expression(arena, if value { "false" } else { "true" }) else {
            return Err(expr);
        };
        move_leading_trivia(arena, &expr, &mut flipped);
        return Ok(flipped);
    }
    let expr = if precedence::level(&expr) < precedence::BOOLEAN_NOT {
        precedence::wrap(arena, expr)
    } else {
        expr
    };
    Ok(negated(arena, expr))
}

#[cfg(test)]
mod tests {
    use super::DefinitionAliasSetPrivateToSetPublic;
    use rustor_base::testing::assert_rule;

    #[test]
    fn flips_literals() {
        assert_rule(
            &DefinitionAliasSetPrivateToSetPublic::default(),
            r#"<?php
use Symfony\Component\DependencyInjection\Alias;
use Symfony\Component\DependencyInjection\Definition;
function run() {
    $definition = new Definition('Example\Foo');
    $definition->setPrivate(false);
    $alias = new Alias('Example\Foo');
    $alias->setPrivate(true);
}"#,
            r#"<?php
use Symfony\Component\DependencyInjection\Alias;
use Symfony\Component\DependencyInjection\Definition;
function run() {
    $definition = new Definition('Example\Foo');
    $definition->setPublic(true);
    $alias = new Alias('Example\Foo');
    $alias->setPublic(false);
}"#,
        );
    }

    #[test]
    fn negates_other_values() {
        assert_rule(
            &DefinitionAliasSetPrivateToSetPublic::default(),
            r#"<?php
use Symfony\Component\DependencyInjection\Definition;
function run(Definition $definition, $var, $other) {
    $definition->setPrivate($var);
    $definition->setPrivate($var && $other);
}"#,
            r#"<?php
use Symfony\Component\DependencyInjection\Definition;
function run(Definition $definition, $var, $other) {
    $definition->setPublic(!$var);
    $definition->setPublic(!($var && $other));
}"#,
        );
    }

    #[test]
    fn leaves_an_unproven_receiver_untouched() {
        assert_rule(
            &DefinitionAliasSetPrivateToSetPublic::default(),
            r#"<?php
function run($definition) {
    $definition->setPrivate(true);
}"#,
            r#"<?php
function run($definition) {
    $definition->setPrivate(true);
}"#,
        );
    }
}
