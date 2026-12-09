//! Replaces `->public()` on each service of a PHP container config with one `$services->defaults()->public()` -
//! port of Rector's FromServicePublicToDefaultsPublicRector.

use std::collections::HashSet;

use php_parser::ast::{ExprClosure, ExprMethodCall, Node};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, replace};
use rustor_base::rule::internal::symfony::{add_defaults_call, is_class_name};

const CONTAINER_CONFIGURATOR: &str =
    "Symfony\\Component\\DependencyInjection\\Loader\\Configurator\\ContainerConfigurator";

/// Moves the public flags. Unlike Rector, drops only an argument-less `->public()` on a `$services->set()` or
/// `$services->load()` chain, as an alias ignores the defaults, and leaves a config alone when it has no
/// `$services = ...` line to put the defaults after, or when its defaults make services private.
pub struct FromServicePublicToDefaultsPublic;

impl Rule for FromServicePublicToDefaultsPublic {
    fn name(&self) -> &'static str {
        "from-service-public-to-defaults-public"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::ExprClosure(closure) = node
                && is_config_closure(closure)
                && let Some(adds_defaults) = refactor(closure)
            {
                changed = true;
                if adds_defaults {
                    add_defaults_call(arena, closure, "public");
                }
            }
            true
        });
        changed
    }
}

fn is_config_closure(closure: &ExprClosure<'_>) -> bool {
    let [Node::Parameter(parameter)] = closure.params.as_deref().unwrap_or_default() else {
        return false;
    };
    parameter
        .r#type
        .as_ref()
        .is_some_and(|type_node| is_class_name(type_node, CONTAINER_CONFIGURATOR))
}

/// Drops the public calls; true when the defaults call still has to be added.
fn refactor(closure: &mut ExprClosure<'_>) -> Option<bool> {
    let statements = closure.stmts.as_deref().unwrap_or_default();
    if !statements.iter().any(is_services_assign) {
        return None;
    }
    let mut public_calls = HashSet::new();
    let (mut has_defaults_public, mut makes_private) = (false, false);
    for statement in statements {
        inspect(statement, &mut |node| {
            let Node::ExprMethodCall(call) = node else {
                return true;
            };
            let name = identifier_name(call.method.as_ref()).unwrap_or_default();
            let has_arguments = call.args.as_ref().is_some_and(|arguments| !arguments.is_empty());
            if name.eq_ignore_ascii_case("private") || name.eq_ignore_ascii_case("public") && has_arguments {
                makes_private = true;
            } else if name.eq_ignore_ascii_case("public") {
                match chain_root(call).as_str() {
                    "defaults" => has_defaults_public = true,
                    "set" | "load" => {
                        public_calls.insert(node_address(node));
                    }
                    _ => {}
                }
            }
            true
        });
    }
    if public_calls.is_empty() || makes_private {
        return None;
    }
    for statement in closure.stmts.iter_mut().flatten() {
        replace(statement, &mut |node| {
            if !public_calls.contains(&node_address(node)) {
                return None;
            }
            match node {
                Node::ExprMethodCall(call) => call.var.take(),
                _ => None,
            }
        });
    }
    Some(!has_defaults_public)
}

/// Matches `$services = ...;`.
fn is_services_assign(statement: &Node<'_>) -> bool {
    let Node::StmtExpression(expression) = statement else {
        return false;
    };
    let Some(Node::ExprAssign(assign)) = &expression.expr else {
        return false;
    };
    is_services_variable(assign.var.as_ref())
}

fn is_services_variable(node: Option<&Node<'_>>) -> bool {
    match node {
        Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()) == Some("$services"),
        _ => false,
    }
}

/// The lowercased method a `$services->name(...)->...` chain starts with, "" for any other chain.
fn chain_root(call: &ExprMethodCall<'_>) -> String {
    let mut current = call;
    while let Some(Node::ExprMethodCall(inner)) = &current.var {
        current = inner;
    }
    if !is_services_variable(current.var.as_ref()) {
        return String::new();
    }
    identifier_name(current.method.as_ref())
        .unwrap_or_default()
        .to_lowercase()
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::FromServicePublicToDefaultsPublic;
    use rustor_base::testing::assert_rule_as;

    /// skip no public
    #[test]
    fn skip_no_public() {
        assert_rule_as(
            &FromServicePublicToDefaultsPublic,
            Version::new(8, 4),
            r#"<?php

namespace Rector\Symfony\Tests\Configs\Rector\Closure\ServiceTagsToDefaultsAutoconfigureRector\Fixture;

use Symfony\Component\DependencyInjection\Loader\Configurator\ContainerConfigurator;

return static function (ContainerConfigurator $containerConfigurator): void {
    $services = $containerConfigurator->services();

    $services->set(SomeCommand::class);

    $services->set(AnotherCommand::class);
};"#,
            r#"<?php

namespace Rector\Symfony\Tests\Configs\Rector\Closure\ServiceTagsToDefaultsAutoconfigureRector\Fixture;

use Symfony\Component\DependencyInjection\Loader\Configurator\ContainerConfigurator;

return static function (ContainerConfigurator $containerConfigurator): void {
    $services = $containerConfigurator->services();

    $services->set(SomeCommand::class);

    $services->set(AnotherCommand::class);
};"#,
        );
    }

    /// some class
    #[test]
    fn some_class() {
        assert_rule_as(
            &FromServicePublicToDefaultsPublic,
            Version::new(8, 4),
            r#"<?php

namespace Rector\Symfony\Tests\Configs\Rector\Closure\ServiceTagsToDefaultsAutoconfigureRector\Fixture;

use Symfony\Component\DependencyInjection\Loader\Configurator\ContainerConfigurator;

return static function (ContainerConfigurator $containerConfigurator): void {
    $services = $containerConfigurator->services();

    $services->set(SomeCommand::class)
        ->public();

    $services->set(AnotherCommand::class)
        ->public();
};"#,
            r#"<?php

namespace Rector\Symfony\Tests\Configs\Rector\Closure\ServiceTagsToDefaultsAutoconfigureRector\Fixture;

use Symfony\Component\DependencyInjection\Loader\Configurator\ContainerConfigurator;

return static function (ContainerConfigurator $containerConfigurator): void {
    $services = $containerConfigurator->services();
    $services->defaults()->public();

    $services->set(SomeCommand::class);

    $services->set(AnotherCommand::class);
};"#,
        );
    }

    /// with existing public defaults
    #[test]
    fn with_existing_public_defaults() {
        assert_rule_as(
            &FromServicePublicToDefaultsPublic,
            Version::new(8, 4),
            r#"<?php

namespace Rector\Symfony\Tests\Configs\Rector\Closure\ServiceTagsToDefaultsAutoconfigureRector\Fixture;

use Symfony\Component\DependencyInjection\Loader\Configurator\ContainerConfigurator;

return static function (ContainerConfigurator $containerConfigurator): void {
    $services = $containerConfigurator->services();

    $services->defaults()->public();

    $services->set(NextCommand::class)
        ->public();
};"#,
            r#"<?php

namespace Rector\Symfony\Tests\Configs\Rector\Closure\ServiceTagsToDefaultsAutoconfigureRector\Fixture;

use Symfony\Component\DependencyInjection\Loader\Configurator\ContainerConfigurator;

return static function (ContainerConfigurator $containerConfigurator): void {
    $services = $containerConfigurator->services();

    $services->defaults()->public();

    $services->set(NextCommand::class);
};"#,
        );
    }

    /// skip alias and private
    #[test]
    fn skip_alias_and_private() {
        assert_rule_as(
            &FromServicePublicToDefaultsPublic,
            Version::new(8, 4),
            r#"<?php

use Symfony\Component\DependencyInjection\Loader\Configurator\ContainerConfigurator;

return static function (ContainerConfigurator $containerConfigurator): void {
    $services = $containerConfigurator->services();

    $services->alias('some', SomeCommand::class)
        ->public();

    $services->set(AnotherCommand::class)
        ->private();
};"#,
            r#"<?php

use Symfony\Component\DependencyInjection\Loader\Configurator\ContainerConfigurator;

return static function (ContainerConfigurator $containerConfigurator): void {
    $services = $containerConfigurator->services();

    $services->alias('some', SomeCommand::class)
        ->public();

    $services->set(AnotherCommand::class)
        ->private();
};"#,
        );
    }
}
