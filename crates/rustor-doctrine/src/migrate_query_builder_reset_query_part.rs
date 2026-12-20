//! Replaces the QueryBuilder `resetQueryPart()` DBAL 3.8 deprecated with the
//! dedicated reset methods.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Argument, IntoNode, Node, Vec as ArenaVec};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::{
    DBAL_QUERY_BUILDER_CLASS, arguments, is_instance, is_method, method_call, method_name, node_address,
    remove_arguments, rename_method,
};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::phpstring;
use rustor_base::rule::internal::scope::{self, Scope};
use rustor_base::rule::internal::snippet;
use rustor_base::rule::internal::types::Types;

/// The reset method of each query part, `distinct` aside.
const PART_TO_METHOD: &[(&str, &str)] = &[
    ("where", "resetWhere"),
    ("groupBy", "resetGroupBy"),
    ("having", "resetHaving"),
    ("orderBy", "resetOrderBy"),
];

/// Turns `$queryBuilder->resetQueryPart('where')` into
/// `$queryBuilder->resetWhere()` (groupBy, having and orderBy alike),
/// `resetQueryPart('distinct')` into `distinct(false)`, and
/// `resetQueryParts(['where', 'orderBy'])` into `resetWhere()->resetOrderBy()`,
/// on a receiver proven a DBAL QueryBuilder that does not declare its own
/// method of that name.
#[derive(Default)]
pub struct MigrateQueryBuilderResetQueryPart {
    class_registry: Option<Arc<Registry>>,
}

impl MigrateQueryBuilderResetQueryPart {
    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        MigrateQueryBuilderResetQueryPart {
            class_registry: Some(class_registry),
        }
    }

    /// Whether the receiver is a project subclass of the builder declaring its
    /// own method of that name - DBAL 4 removed `resetQueryPart()`, so a
    /// subclass may keep one.
    fn is_custom_method<'t, 'a>(
        &self,
        resolver: &Types<'_>,
        receiver: &Node<'_>,
        scope: &Scope<'t, 'a>,
        method_name: &str,
    ) -> bool {
        let Some(registry) = self.class_registry.as_deref() else {
            return false;
        };
        let names = match resolver.object_types(receiver, scope) {
            Some(names) => names,
            None => match resolver.nullable_object_type(receiver, scope) {
                Some((name, _)) => vec![name],
                None => return false,
            },
        };
        names.iter().any(|name| {
            let name = name.strip_prefix('\\').unwrap_or(name);
            !name.eq_ignore_ascii_case(DBAL_QUERY_BUILDER_CLASS)
                && registry.inherits_visible_method(name, method_name).0
        })
    }
}

impl Rule for MigrateQueryBuilderResetQueryPart {
    fn name(&self) -> &'static str {
        "doctrine-migrate-query-builder-reset-query-part"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changes: HashMap<usize, std::vec::Vec<String>> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = context.object_types(tree, self.class_registry.as_deref());
            scope::walk(tree, &mut |node, scope| {
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                if !is_method(call, &["resetQueryPart", "resetQueryParts"]) {
                    return;
                }
                let Some(arguments) = arguments(call.args.as_deref()) else {
                    return;
                };
                let [argument] = arguments.as_slice() else {
                    return;
                };
                if argument.name.is_some() || argument.variadic_tkn.is_some() {
                    return;
                }
                let Some(parts) = argument.expr.as_ref().and_then(query_parts) else {
                    return;
                };
                let Some(receiver) = call.var.as_ref() else {
                    return;
                };
                if !is_instance(&resolver, receiver, scope, DBAL_QUERY_BUILDER_CLASS) {
                    return;
                }
                let method = method_name(call).unwrap_or_default();
                if self.is_custom_method(&resolver, receiver, scope, method) {
                    return;
                }
                if parts
                    .iter()
                    .all(|part| part == "distinct" || reset_method(part).is_some())
                {
                    changes.insert(node_address(node), parts);
                }
            });
        }
        if changes.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            let Some(parts) = changes.get(&node_address(node)) else {
                return true;
            };
            let Node::ExprMethodCall(call) = node else {
                return true;
            };
            let Some((last, leading)) = parts.split_last() else {
                return true;
            };
            if let Some(mut receiver) = call.var.take() {
                for part in leading {
                    receiver = match (part.as_str(), snippet::parse_expression(arena, "false")) {
                        ("distinct", Some(false_constant)) => {
                            method_call(arena, receiver, "distinct", vec![false_constant])
                        }
                        _ => method_call(arena, receiver, reset_method(part).unwrap_or_default(), vec![]),
                    };
                }
                call.var = Some(receiver);
            }
            if last == "distinct" {
                let Some(false_constant) = snippet::parse_expression(arena, "false") else {
                    return true;
                };
                let first_argument =
                    call.args
                        .as_deref()
                        .unwrap_or_default()
                        .first()
                        .and_then(|argument| match argument {
                            Node::Argument(argument) => argument.expr.as_ref(),
                            _ => None,
                        });
                let value = match first_argument {
                    Some(expr) => snippet::replacement(arena, false_constant, expr),
                    None => false_constant,
                };
                rename_method(arena, call, "distinct");
                let mut arguments = ArenaVec::new_in(arena);
                arguments.push(
                    Argument {
                        expr: Some(value),
                        ..Default::default()
                    }
                    .node(arena),
                );
                call.args = Some(arguments);
                call.separator_tkns = None;
                return true;
            }
            rename_method(arena, call, reset_method(last).unwrap_or_default());
            remove_arguments(call);
            true
        });
        true
    }
}

fn reset_method(part: &str) -> Option<&'static str> {
    PART_TO_METHOD
        .iter()
        .find(|(name, _)| *name == part)
        .map(|(_, method)| *method)
}

/// The part names a reset call passes: one string, or a non-empty array of
/// strings.
fn query_parts(expr: &Node<'_>) -> Option<std::vec::Vec<String>> {
    let decode = |node: &Node<'_>| -> Option<String> {
        let Node::ScalarString(literal) = node else {
            return None;
        };
        let (value, _) = phpstring::decode(text(literal.value).as_bytes())?;
        String::from_utf8(value).ok()
    };
    if let Node::ScalarString(_) = expr {
        return decode(expr).map(|part| vec![part]);
    }
    let Node::ExprArray(array) = expr else {
        return None;
    };
    let items = array.items.as_deref().unwrap_or_default();
    if items.is_empty() {
        return None;
    }
    items
        .iter()
        .map(|item| match item {
            Node::ExprArrayItem(item) if item.ellipsis_tkn.is_none() => item.val.as_ref().and_then(decode),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::ast::Arena;
    use php_parser::version::Version;
    use php_parser::{Config, parse};

    use super::MigrateQueryBuilderResetQueryPart;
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
        let changed = MigrateQueryBuilderResetQueryPart::with_registry(Arc::new(registry)).apply(&mut root, &context);
        let actual = print(&root);
        assert!(changed || before == actual, "rule changed the tree but returned false");
        assert_eq!(actual, expected, "\nexpected:\n{expected}\n\ngot:\n{actual}");
    }

    #[test]
    fn replaces_the_query_parts_with_dedicated_reset_methods() {
        check(
            "<?php
use Doctrine\\DBAL\\Query\\QueryBuilder;
final class SomeRepository
{
    public function getQueryPart(QueryBuilder $queryBuilder)
    {
        $queryBuilder->resetQueryPart('distinct');
        $queryBuilder->resetQueryPart('where');
        $queryBuilder->resetQueryPart('orderBy');
        $queryBuilder->resetQueryPart('select');
    }
}",
            "<?php
use Doctrine\\DBAL\\Query\\QueryBuilder;
final class SomeRepository
{
    public function getQueryPart(QueryBuilder $queryBuilder)
    {
        $queryBuilder->distinct(false);
        $queryBuilder->resetWhere();
        $queryBuilder->resetOrderBy();
        $queryBuilder->resetQueryPart('select');
    }
}",
        );
    }

    #[test]
    fn resolves_a_builder_created_with_new() {
        check(
            "<?php
use Doctrine\\DBAL\\Query\\QueryBuilder;
final class SomeRepository
{
    public function getQueryPart($connection)
    {
        $queryBuilder = new QueryBuilder($connection);
        $queryBuilder->resetQueryPart('having');
    }
}",
            "<?php
use Doctrine\\DBAL\\Query\\QueryBuilder;
final class SomeRepository
{
    public function getQueryPart($connection)
    {
        $queryBuilder = new QueryBuilder($connection);
        $queryBuilder->resetHaving();
    }
}",
        );
    }

    #[test]
    fn chains_the_reset_methods_of_reset_query_parts() {
        check(
            "<?php
use Doctrine\\DBAL\\Query\\QueryBuilder;
final class SomeRepository
{
    public function getQueryPart(QueryBuilder $queryBuilder)
    {
        $queryBuilder->resetQueryParts(['distinct', 'where', 'orderBy']);
        $queryBuilder->resetQueryParts(['where', 'select']);
        $queryBuilder->resetQueryParts();
    }
}",
            "<?php
use Doctrine\\DBAL\\Query\\QueryBuilder;
final class SomeRepository
{
    public function getQueryPart(QueryBuilder $queryBuilder)
    {
        $queryBuilder->distinct(false)->resetWhere()->resetOrderBy();
        $queryBuilder->resetQueryParts(['where', 'select']);
        $queryBuilder->resetQueryParts();
    }
}",
        );
    }

    #[test]
    fn skips_a_subclass_declaring_its_own_reset_query_part() {
        let source = "<?php
use Doctrine\\DBAL\\Query\\QueryBuilder;
final class CustomBuilder extends QueryBuilder
{
    public function resetQueryPart(string $queryPartName): static
    {
        return $this;
    }

    public function run(): void
    {
        $this->resetQueryPart('where');
    }
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_receiver_of_unknown_type_untouched() {
        let source = "<?php
final class SomeRepository
{
    public function getQueryPart($queryBuilder)
    {
        $queryBuilder->resetQueryPart('where');
    }
}";
        check(source, source);
    }
}
