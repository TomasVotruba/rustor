//! Replaces the DBAL platform `getName()` comparisons removed in DBAL 4 with an
//! `instanceof` check of the platform class.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{ExprMethodCall, Node};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docclass::{self, Imports};
use rustor_base::rule::internal::doctrine::{
    arguments, find_property, is_instance, is_method, is_subtype, node_address,
};
use rustor_base::rule::internal::localcallee::is_this;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{clone, replace};
use rustor_base::rule::internal::phpstring;
use rustor_base::rule::internal::scope::{self, Scope};
use rustor_base::rule::internal::snippet;
use rustor_base::rule::internal::types::Types;

const ABSTRACT_PLATFORM_CLASS: &str = "Doctrine\\DBAL\\Platforms\\AbstractPlatform";

const PLATFORM_CLASSES: &[(&str, &str)] = &[
    ("postgresql", "Doctrine\\DBAL\\Platforms\\PostgreSQLPlatform"),
    ("mysql", "Doctrine\\DBAL\\Platforms\\MySQLPlatform"),
    ("sqlite", "Doctrine\\DBAL\\Platforms\\SqlitePlatform"),
    ("oracle", "Doctrine\\DBAL\\Platforms\\OraclePlatform"),
    ("mssql", "Doctrine\\DBAL\\Platforms\\SQLServerPlatform"),
    ("db2", "Doctrine\\DBAL\\Platforms\\DB2Platform"),
];

/// Turns `$platform->getName() === 'postgresql'` (either side, `==` too) into
/// `$platform instanceof \Doctrine\DBAL\Platforms\PostgreSQLPlatform`, on a
/// receiver proven an AbstractPlatform, a property typed by its `@var` tag
/// alone included, as PHPStan reads it.
#[derive(Default)]
pub struct PlatformGetNameToInstanceof {
    class_registry: Option<Arc<Registry>>,
}

impl PlatformGetNameToInstanceof {
    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        PlatformGetNameToInstanceof {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for PlatformGetNameToInstanceof {
    fn name(&self) -> &'static str {
        "doctrine-platform-get-name-to-instanceof"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut replacements: HashMap<usize, Node<'a>> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = context.object_types(tree, self.class_registry.as_deref());
            let imports = docclass::collect(tree);
            scope::walk(tree, &mut |node, scope| {
                let (left, right) = match node {
                    Node::ExprBinaryIdentical(typed) => (typed.left.as_ref(), typed.right.as_ref()),
                    Node::ExprBinaryEqual(typed) => (typed.left.as_ref(), typed.right.as_ref()),
                    _ => return,
                };
                let Some((literal, call)) = matched(left, right).or_else(|| matched(right, left)) else {
                    return;
                };
                if !is_method(call, &["getName"]) {
                    return;
                }
                if !arguments(call.args.as_deref()).is_some_and(|arguments| arguments.is_empty()) {
                    return;
                }
                let Some((name, _)) = phpstring::decode(literal.as_bytes()) else {
                    return;
                };
                let Some((_, platform_class)) = PLATFORM_CLASSES
                    .iter()
                    .find(|(platform, _)| platform.as_bytes() == name.as_slice())
                else {
                    return;
                };
                let Some(receiver) = call.var.as_ref() else {
                    return;
                };
                if !is_instance(&resolver, receiver, scope, ABSTRACT_PLATFORM_CLASS)
                    && !is_doc_typed_platform(&resolver, &imports, receiver, scope)
                {
                    return;
                }
                let Some(Node::ExprInstanceOf(instance_of)) =
                    snippet::parse_expression(arena, &format!("$platform instanceof \\{platform_class}"))
                else {
                    return;
                };
                instance_of.expr = Some(clone(arena, receiver));
                replacements.insert(
                    node_address(node),
                    snippet::replacement(arena, Node::ExprInstanceOf(instance_of), node),
                );
            });
        }
        if replacements.is_empty() {
            return false;
        }
        let mut changed = false;
        replace(root, &mut |node| {
            let replacement = replacements.remove(&node_address(node));
            changed |= replacement.is_some();
            replacement
        });
        changed
    }
}

/// The string literal's source and the method call, when the sides are those.
fn matched<'t, 'a>(
    literal_side: Option<&'t Node<'a>>,
    call_side: Option<&'t Node<'a>>,
) -> Option<(&'a str, &'t ExprMethodCall<'a>)> {
    let Some(Node::ScalarString(literal)) = literal_side else {
        return None;
    };
    let Some(Node::ExprMethodCall(call)) = call_side else {
        return None;
    };
    Some((text(literal.value), call))
}

/// Whether expr is a `$this->property` with no native type whose `@var` tag
/// names an AbstractPlatform.
fn is_doc_typed_platform<'t, 'a>(
    resolver: &Types<'_>,
    imports: &Imports,
    expr: &Node<'_>,
    scope: &Scope<'t, 'a>,
) -> bool {
    let Node::ExprPropertyFetch(fetch) = expr else {
        return false;
    };
    if !is_this(fetch.var.as_ref()) {
        return false;
    }
    let Some(name) = identifier_name(fetch.prop.as_ref()) else {
        return false;
    };
    let Some(property) = find_property(scope.class_like, name) else {
        return false;
    };
    if property.r#type.is_some() {
        return false;
    }
    imports
        .resolve(property.doc_type.trim())
        .is_some_and(|class_name| is_subtype(resolver, &class_name, ABSTRACT_PLATFORM_CLASS))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::ast::Arena;
    use php_parser::version::Version;
    use php_parser::{Config, parse};

    use super::PlatformGetNameToInstanceof;
    use rustor_base::classresolver::Registry;
    use rustor_base::rector::{FileContext, Rule};
    use rustor_base::testing::print;

    fn check(source: &str, expected: &str) {
        let arena = Arena::new();
        let config = Config {
            version: Some(Version::new(8, 3)),
        };
        let mut root = parse(&arena, source.as_bytes(), config)
            .expect("supported version")
            .root
            .expect("root node");
        let context = FileContext::new(&arena, &mut root);
        let mut registry = Registry::new();
        registry.collect(&root);
        let before = print(&root);
        let changed = PlatformGetNameToInstanceof::with_registry(Arc::new(registry)).apply(&mut root, &context);
        let actual = print(&root);
        assert!(changed || before == actual, "rule changed the tree but returned false");
        assert_eq!(actual, expected, "\nexpected:\n{expected}\n\ngot:\n{actual}");
    }

    #[test]
    fn replaces_get_name_comparisons_on_either_side() {
        check(
            "<?php
use Doctrine\\DBAL\\Platforms\\AbstractPlatform;
class TestMigration
{
    public function run(AbstractPlatform $platform): void
    {
        if ('postgresql' === $platform->getName()) {
        }
        if ($platform->getName() == 'mysql') {
        }
        if ($platform->getName() === 'unknown_db') {
        }
    }
}",
            "<?php
use Doctrine\\DBAL\\Platforms\\AbstractPlatform;
class TestMigration
{
    public function run(AbstractPlatform $platform): void
    {
        if ($platform instanceof \\Doctrine\\DBAL\\Platforms\\PostgreSQLPlatform) {
        }
        if ($platform instanceof \\Doctrine\\DBAL\\Platforms\\MySQLPlatform) {
        }
        if ($platform->getName() === 'unknown_db') {
        }
    }
}",
        );
    }

    #[test]
    fn leaves_a_receiver_of_unknown_type_untouched() {
        let source = "<?php
class SkipTest
{
    public function run($someObject): void
    {
        if ($someObject->getName() === 'postgresql') {
            return;
        }
        if ('postgresql' === $someObject->getDatabaseType()) {
            return;
        }
    }
}";
        check(source, source);
    }

    #[test]
    fn trusts_a_docblock_only_property_type() {
        check(
            "<?php
use Doctrine\\DBAL\\Platforms\\AbstractPlatform;
class TestMigration
{
    /** @var AbstractPlatform */
    public $platform;
    public function run(): void
    {
        if ($this->platform->getName() === 'postgresql') {
        }
    }
}",
            "<?php
use Doctrine\\DBAL\\Platforms\\AbstractPlatform;
class TestMigration
{
    /** @var AbstractPlatform */
    public $platform;
    public function run(): void
    {
        if ($this->platform instanceof \\Doctrine\\DBAL\\Platforms\\PostgreSQLPlatform) {
        }
    }
}",
        );
    }
}
