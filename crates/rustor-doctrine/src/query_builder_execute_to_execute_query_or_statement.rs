//! Splits the DBAL QueryBuilder `execute()` deprecated in 3.1 into
//! `executeQuery()` and `executeStatement()`.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::{
    DBAL_QUERY_BUILDER_CLASS, is_instance, is_method, method_name, node_address, rename_method_calls,
};
use rustor_base::rule::internal::objecttype::{self, Resolver};

/// The DBAL QueryBuilder methods returning the builder itself, lowercased, so a
/// chain of them keeps the root's type.
const FLUENT_METHODS: &[&str] = &[
    "select",
    "addselect",
    "distinct",
    "delete",
    "update",
    "insert",
    "from",
    "join",
    "innerjoin",
    "leftjoin",
    "rightjoin",
    "set",
    "where",
    "andwhere",
    "orwhere",
    "groupby",
    "addgroupby",
    "setvalue",
    "values",
    "having",
    "andhaving",
    "orhaving",
    "orderby",
    "addorderby",
    "setparameter",
    "setparameters",
    "setfirstresult",
    "setmaxresults",
    "resetqueryparts",
    "resetquerypart",
];

/// Renames `execute()` on a DBAL QueryBuilder chain to `executeQuery()` when the
/// chain selects, or `executeStatement()` when it inserts, updates or deletes.
/// The chain must start at an expression proven a QueryBuilder and pass only
/// through methods returning the builder itself.
#[derive(Default)]
pub struct QueryBuilderExecuteToExecuteQueryOrStatement {
    class_registry: Option<Arc<Registry>>,
}

impl QueryBuilderExecuteToExecuteQueryOrStatement {
    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        QueryBuilderExecuteToExecuteQueryOrStatement {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for QueryBuilderExecuteToExecuteQueryOrStatement {
    fn name(&self) -> &'static str {
        "doctrine-query-builder-execute-to-execute-query-or-statement"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut renamed = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                if !is_method(call, &["execute"]) {
                    return;
                }
                let Some((new_name, receiver)) = resolve_new_name(call.var.as_ref()) else {
                    return;
                };
                if is_instance(&resolver, receiver, scope, DBAL_QUERY_BUILDER_CLASS) {
                    renamed.insert(node_address(node), new_name);
                }
            });
        }
        if renamed.is_empty() {
            return false;
        }
        rename_method_calls(context.arena, root, &renamed);
        true
    }
}

/// Walks the fluent chain below `execute()`: the nearest select decides
/// executeQuery, the nearest insert, update or delete executeStatement. Returns
/// the chain's root too.
fn resolve_new_name<'t, 'a>(mut expr: Option<&'t Node<'a>>) -> Option<(&'static str, &'t Node<'a>)> {
    let mut new_name = None;
    while let Some(Node::ExprMethodCall(call)) = expr {
        let name = method_name(call)?;
        if !FLUENT_METHODS.contains(&name.to_lowercase().as_str()) {
            return None;
        }
        if new_name.is_none() {
            new_name = match name {
                "select" | "addSelect" => Some("executeQuery"),
                "insert" | "update" | "delete" => Some("executeStatement"),
                _ => None,
            };
        }
        expr = call.var.as_ref();
    }
    Some((new_name?, expr?))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::ast::Arena;
    use php_parser::version::Version;
    use php_parser::{Config, parse};

    use super::QueryBuilderExecuteToExecuteQueryOrStatement;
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
        let changed =
            QueryBuilderExecuteToExecuteQueryOrStatement::with_registry(Arc::new(registry)).apply(&mut root, &context);
        let actual = print(&root);
        assert!(changed || before == actual, "rule changed the tree but returned false");
        assert_eq!(actual, expected, "\nexpected:\n{expected}\n\ngot:\n{actual}");
    }

    #[test]
    fn renames_execute_after_a_select_to_execute_query() {
        check(
            "<?php
use Doctrine\\DBAL\\Query\\QueryBuilder;
final class ReplaceSelect
{
    public function run(QueryBuilder $queryBuilder): void
    {
        $queryBuilder
            ->select('u.id')
            ->from('user', 'u')
            ->where('u.active = true')
            ->execute();
    }
}",
            "<?php
use Doctrine\\DBAL\\Query\\QueryBuilder;
final class ReplaceSelect
{
    public function run(QueryBuilder $queryBuilder): void
    {
        $queryBuilder
            ->select('u.id')
            ->from('user', 'u')
            ->where('u.active = true')
            ->executeQuery();
    }
}",
        );
    }

    #[test]
    fn renames_execute_after_an_update_to_execute_statement() {
        check(
            "<?php
use Doctrine\\DBAL\\Query\\QueryBuilder;
final class ReplaceUpdate
{
    public function run(QueryBuilder $queryBuilder): void
    {
        $queryBuilder->update('user', 'u')->set('u.active', ':active')->execute();
    }
}",
            "<?php
use Doctrine\\DBAL\\Query\\QueryBuilder;
final class ReplaceUpdate
{
    public function run(QueryBuilder $queryBuilder): void
    {
        $queryBuilder->update('user', 'u')->set('u.active', ':active')->executeStatement();
    }
}",
        );
    }

    #[test]
    fn leaves_a_chain_without_select_or_statement_untouched() {
        let source = "<?php
use Doctrine\\DBAL\\Query\\QueryBuilder;
final class Skip
{
    public function run(QueryBuilder $queryBuilder): void
    {
        $queryBuilder->where('u.id = :id')->execute();
    }
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_chain_through_an_unknown_method_untouched() {
        let source = "<?php
use Doctrine\\DBAL\\Query\\QueryBuilder;
final class Skip
{
    public function run(QueryBuilder $queryBuilder): void
    {
        $queryBuilder->select('u.id')->getConnection()->execute();
    }
}";
        check(source, source);
    }
}
