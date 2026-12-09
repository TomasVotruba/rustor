//! Spreads the array DBAL 2.11 stopped taking in the QueryBuilder select and
//! group-by methods into one argument each.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Argument, ExprArray, IntoNode, Node, Vec};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::{DBAL_QUERY_BUILDER_CLASS, arguments, is_instance, is_method};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::objecttype::{self, Resolver};

/// Turns `$queryBuilder->select(['u.id', 'p.id'])` into
/// `$queryBuilder->select('u.id', 'p.id')`, likewise addSelect(), groupBy() and
/// addGroupBy(), on a receiver proven a DBAL QueryBuilder.
#[derive(Default)]
pub struct ExtractArrayArgOnQueryBuilderSelect {
    class_registry: Option<Arc<Registry>>,
}

impl ExtractArrayArgOnQueryBuilderSelect {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        ExtractArrayArgOnQueryBuilderSelect {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for ExtractArrayArgOnQueryBuilderSelect {
    fn name(&self) -> &'static str {
        "doctrine-extract-array-arg-on-query-builder-select"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut spread_calls = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                if !is_method(call, &["select", "addSelect", "groupBy", "addGroupBy"]) {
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
                let Some(Node::ExprArray(array)) = argument.expr.as_ref() else {
                    return;
                };
                if call
                    .var
                    .as_ref()
                    .is_some_and(|var| is_instance(&resolver, var, scope, DBAL_QUERY_BUILDER_CLASS))
                    && spreadable(array)
                {
                    spread_calls.insert(std::ptr::from_ref(&**call) as usize);
                }
            });
        }
        if spread_calls.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            let Node::ExprMethodCall(call) = node else {
                return true;
            };
            if !spread_calls.contains(&(std::ptr::from_ref(&**call) as usize)) {
                return true;
            }
            let Some(Node::Argument(argument)) = call.args.as_mut().and_then(|args| args.first_mut()) else {
                return true;
            };
            let Some(Node::ExprArray(array)) = argument.expr.as_mut() else {
                return true;
            };
            let mut items = array.items.take().unwrap_or_else(|| Vec::new_in(arena));
            let mut separators = array.separator_tkns.take().unwrap_or_else(|| Vec::new_in(arena));
            if matches!(items.last(), Some(Node::ExprArrayItem(last)) if last.val.is_none()) {
                items.pop();
            }
            let mut new_arguments = Vec::new_in(arena);
            for item in items {
                if let Node::ExprArrayItem(item) = item {
                    new_arguments.push(
                        Argument {
                            expr: item.val.take(),
                            ..Default::default()
                        }
                        .node(arena),
                    );
                }
            }
            separators.truncate(new_arguments.len().saturating_sub(1));
            call.args = Some(new_arguments);
            call.separator_tkns = Some(separators);
            true
        });
        true
    }
}

/// Whether every array item, a trailing empty one aside, is a plain value
/// without key, by-reference mark or spread.
fn spreadable(array: &ExprArray<'_>) -> bool {
    let mut items = array.items.as_deref().unwrap_or_default();
    if let [rest @ .., Node::ExprArrayItem(last)] = items
        && last.val.is_none()
    {
        items = rest;
    }
    items.iter().all(|item| {
        matches!(item, Node::ExprArrayItem(item)
            if item.val.is_some() && item.key.is_none() && item.ampersand_tkn.is_none() && item.ellipsis_tkn.is_none())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{assert_rule, with_root};

    fn check(source: &str, expected: &str) {
        let mut registry = Registry::new();
        with_root(source, |_, root| registry.collect(root));
        assert_rule(
            &ExtractArrayArgOnQueryBuilderSelect::with_registry(Arc::new(registry)),
            source,
            expected,
        );
    }

    #[test]
    fn spreads_the_array_of_a_select_on_a_query_builder() {
        check(
            r#"<?php
final class SomeClass
{
    function query(\Doctrine\DBAL\Query\QueryBuilder $queryBuilder)
    {
        $query = $queryBuilder->select(['u.id', 'p.id']);
        $query = $queryBuilder->addGroupBy(['u.id', 'p.id', ]);
    }
}"#,
            r#"<?php
final class SomeClass
{
    function query(\Doctrine\DBAL\Query\QueryBuilder $queryBuilder)
    {
        $query = $queryBuilder->select('u.id', 'p.id');
        $query = $queryBuilder->addGroupBy('u.id', 'p.id');
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_plain_argument_and_a_keyed_array_untouched() {
        check(
            r#"<?php
final class SomeClass
{
    function query(\Doctrine\DBAL\Query\QueryBuilder $queryBuilder)
    {
        $query = $queryBuilder->select('u.id');
        $query = $queryBuilder->select(['id' => 'u.id']);
    }
}"#,
            r#"<?php
final class SomeClass
{
    function query(\Doctrine\DBAL\Query\QueryBuilder $queryBuilder)
    {
        $query = $queryBuilder->select('u.id');
        $query = $queryBuilder->select(['id' => 'u.id']);
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_receiver_of_unknown_type_untouched() {
        check(
            r#"<?php
final class SomeClass
{
    function query(mixed $queryBuilder)
    {
        $query = $queryBuilder->select(['u.id', 'p.id']);
    }
}"#,
            r#"<?php
final class SomeClass
{
    function query(mixed $queryBuilder)
    {
        $query = $queryBuilder->select(['u.id', 'p.id']);
    }
}"#,
        );
    }
}
