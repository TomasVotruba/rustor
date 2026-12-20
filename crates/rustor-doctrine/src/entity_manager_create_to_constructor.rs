//! Replaces `EntityManager::create()`, deprecated in Doctrine ORM 2.14, with
//! the constructor - port of Rector's EntityManagerCreateToConstructorRector.
//! Connection params go through `DriverManager::getConnection()`, as create()
//! did.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::Node;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::positional_arguments;
use rustor_base::rule::internal::doctrine::is_instance;
use rustor_base::rule::internal::localvalue::sole_definition;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::replace;
use rustor_base::rule::internal::scope::{self, Scope};
use rustor_base::rule::internal::snippet;

const ENTITY_MANAGER_CLASS: &str = "Doctrine\\ORM\\EntityManager";
const CONNECTION_CLASS: &str = "Doctrine\\DBAL\\Connection";
const DRIVER_MANAGER_CLASS: &str = "Doctrine\\DBAL\\DriverManager";

/// Turns `EntityManager::create($connection, $config)` into
/// `new \Doctrine\ORM\EntityManager($connection, $config)` when the first
/// argument is proven a DBAL Connection, and wraps it in
/// `DriverManager::getConnection()` when it is proven an array of params.
#[derive(Default)]
pub struct EntityManagerCreateToConstructor {
    class_registry: Option<Arc<Registry>>,
}

impl EntityManagerCreateToConstructor {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        EntityManagerCreateToConstructor {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for EntityManagerCreateToConstructor {
    fn name(&self) -> &'static str {
        "doctrine-entity-manager-create-to-constructor"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut replacements: HashMap<usize, String> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = context.object_types(tree, self.class_registry.as_deref());
            scope::walk(tree, &mut |node, scope| {
                let Node::ExprStaticCall(call) = node else {
                    return;
                };
                let class_name = call.class.as_ref().and_then(resolved_name).unwrap_or_default();
                if !class_name
                    .strip_prefix('\\')
                    .unwrap_or(class_name)
                    .eq_ignore_ascii_case(ENTITY_MANAGER_CLASS)
                    || !identifier_name(call.call.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("create"))
                {
                    return;
                }
                let Some(arguments) = positional_arguments(call.args.as_deref().unwrap_or_default()) else {
                    return;
                };
                if arguments.len() < 2 {
                    return;
                }
                let mut printed: Vec<String> = arguments
                    .iter()
                    .map(|argument| argument.expr.as_ref().map(snippet::print).unwrap_or_default())
                    .collect();
                let Some(first) = arguments[0].expr.as_ref() else {
                    return;
                };
                if is_array(tree, first, scope) {
                    // mirrors EntityManager::createConnection()
                    printed[0] = format!(
                        "\\{DRIVER_MANAGER_CLASS}::getConnection({})",
                        printed[..printed.len().min(3)].join(", ")
                    );
                } else if !is_instance(&resolver, first, scope, CONNECTION_CLASS) {
                    return;
                }
                replacements.insert(
                    std::ptr::from_ref(&**call) as usize,
                    format!("new \\{ENTITY_MANAGER_CLASS}({})", printed.join(", ")),
                );
            });
        }
        if replacements.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        replace(root, &mut |node| {
            let Node::ExprStaticCall(call) = node else {
                return None;
            };
            let code = replacements.get(&(std::ptr::from_ref(&**call) as usize))?;
            let replacement = snippet::parse_expression(arena, code)?;
            changed = true;
            Some(snippet::replacement(arena, replacement, node))
        });
        changed
    }
}

/// Whether expr is an array literal, or a local variable whose only definition
/// is one or an `array` typed parameter.
fn is_array<'t, 'a>(root: &'t Node<'a>, expr: &Node<'_>, scope: &Scope<'t, 'a>) -> bool {
    if matches!(expr, Node::ExprArray(_)) {
        return true;
    }
    let Node::ExprVariable(variable) = expr else {
        return false;
    };
    let Some(name) = identifier_name(variable.name.as_ref()) else {
        return false;
    };
    if name == "$this" {
        return false;
    }
    let Some((value, parameter)) = sole_definition(root, name, scope) else {
        return false;
    };
    let Some(Node::Parameter(parameter)) = parameter else {
        return matches!(value, Some(Node::ExprArray(_)));
    };
    if parameter
        .default_value
        .as_ref()
        .is_some_and(|default| !matches!(default, Node::ExprArray(_)))
    {
        return false;
    }
    identifier_name(parameter.r#type.as_ref()).is_some_and(|type_name| type_name.eq_ignore_ascii_case("array"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&EntityManagerCreateToConstructor::new(), source, expected);
    }

    #[test]
    fn passes_a_connection_to_the_constructor() {
        check(
            r#"<?php
namespace App;
use Doctrine\DBAL\Connection;
use Doctrine\ORM\EntityManager;

final class Some
{
    public function run(Connection $connection, $config)
    {
        return EntityManager::create($connection, $config);
    }
}
"#,
            r#"<?php
namespace App;
use Doctrine\DBAL\Connection;
use Doctrine\ORM\EntityManager;

final class Some
{
    public function run(Connection $connection, $config)
    {
        return new \Doctrine\ORM\EntityManager($connection, $config);
    }
}
"#,
        );
    }

    #[test]
    fn wraps_connection_params_in_getconnection() {
        check(
            r#"<?php
namespace App;
use Doctrine\ORM\EntityManager;

final class Some
{
    public function run(array $params, $config, $eventManager)
    {
        $entityManager = EntityManager::create(['driver' => 'pdo_sqlite'], $config);
        $entityManager = EntityManager::create($params, $config, $eventManager);
    }
}
"#,
            r#"<?php
namespace App;
use Doctrine\ORM\EntityManager;

final class Some
{
    public function run(array $params, $config, $eventManager)
    {
        $entityManager = new \Doctrine\ORM\EntityManager(\Doctrine\DBAL\DriverManager::getConnection(['driver' => 'pdo_sqlite'], $config), $config);
        $entityManager = new \Doctrine\ORM\EntityManager(\Doctrine\DBAL\DriverManager::getConnection($params, $config, $eventManager), $config, $eventManager);
    }
}
"#,
        );
    }

    #[test]
    fn skips_an_unknown_first_argument_a_single_argument_and_another_class() {
        check(
            r#"<?php
namespace App;
use Doctrine\ORM\EntityManager;

final class Some
{
    public function run($connection, $config)
    {
        EntityManager::create($connection, $config);
        EntityManager::create([]);
        SomeFactory::create([], $config);
    }
}
"#,
            r#"<?php
namespace App;
use Doctrine\ORM\EntityManager;

final class Some
{
    public function run($connection, $config)
    {
        EntityManager::create($connection, $config);
        EntityManager::create([]);
        SomeFactory::create([], $config);
    }
}
"#,
        );
    }
}
