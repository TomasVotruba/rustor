//! Renames the DBAL 2 fetch methods to their DBAL 3 names, a port of Rector's ReplaceFetchAllMethodCallRector:
//! `fetchAll()` and `fetchArray()` on a Connection become `fetchAllAssociative()` and `fetchNumeric()`; on a
//! ResultStatement `fetchColumn()` becomes `fetchOne()` and `fetchAll(\PDO::FETCH_COLUMN|FETCH_ASSOC)` becomes
//! `fetchFirstColumn()` or `fetchAllAssociative()`. The receiver must be proven one of those.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::Node;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::{arguments, is_instance, is_method, node_address, rename_method};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::objecttype::{self, Resolver};

const CONNECTION_CLASS: &str = "Doctrine\\DBAL\\Connection";
const RESULT_STATEMENT_CLASS: &str = "Doctrine\\DBAL\\Driver\\ResultStatement";

/// Renames the fetch methods on a proven Connection or ResultStatement.
#[derive(Default)]
pub struct ReplaceFetchAllMethodCall {
    registry: Option<Arc<Registry>>,
}

impl ReplaceFetchAllMethodCall {
    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(registry: Arc<Registry>) -> Self {
        ReplaceFetchAllMethodCall {
            registry: Some(registry),
        }
    }
}

impl Rule for ReplaceFetchAllMethodCall {
    fn name(&self) -> &'static str {
        "doctrine-replace-fetch-all-method-call"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        // call address -> the new name, and whether the arguments go
        let mut changed: HashMap<usize, (&str, bool)> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                if !is_method(call, &["fetchAll", "fetchArray", "fetchColumn"]) {
                    return;
                }
                let Some(arguments) = arguments(call.args.as_deref()) else {
                    return;
                };
                if call
                    .var
                    .as_ref()
                    .is_some_and(|expr| is_instance(&resolver, expr, scope, CONNECTION_CLASS))
                {
                    if is_method(call, &["fetchAll"]) {
                        changed.insert(node_address(node), ("fetchAllAssociative", false));
                    } else if is_method(call, &["fetchArray"]) {
                        changed.insert(node_address(node), ("fetchNumeric", false));
                    }
                } else if call
                    .var
                    .as_ref()
                    .is_some_and(|expr| is_instance(&resolver, expr, scope, RESULT_STATEMENT_CLASS))
                {
                    if is_method(call, &["fetchColumn"]) {
                        changed.insert(node_address(node), ("fetchOne", false));
                        return;
                    }
                    if !is_method(call, &["fetchAll"]) {
                        return;
                    }
                    if let Some(name) = arguments
                        .first()
                        .and_then(|argument| argument.expr.as_ref())
                        .and_then(fetch_mode_method)
                    {
                        changed.insert(node_address(node), (name, true));
                    }
                }
            });
        }
        if changed.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            let address = node_address(node);
            if let Node::ExprMethodCall(call) = node
                && let Some(&(name, remove_arguments)) = changed.get(&address)
            {
                rename_method(arena, call, name);
                if remove_arguments {
                    call.args = None;
                    call.separator_tkns = None;
                }
            }
            true
        });
        true
    }
}

/// Maps `\PDO::FETCH_COLUMN` and `\PDO::FETCH_ASSOC` to the method replacing a fetchAll() in that mode.
fn fetch_mode_method(expr: &Node<'_>) -> Option<&'static str> {
    let Node::ExprClassConstFetch(fetch) = expr else {
        return None;
    };
    let class = fetch.class.as_ref().and_then(resolved_name).unwrap_or_default();
    if !class.strip_prefix('\\').unwrap_or(class).eq_ignore_ascii_case("PDO") {
        return None;
    }
    match identifier_name(fetch.r#const.as_ref())? {
        "FETCH_COLUMN" => Some("fetchFirstColumn"),
        "FETCH_ASSOC" => Some("fetchAllAssociative"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::ReplaceFetchAllMethodCall;
    use rustor_base::classresolver::Registry;
    use rustor_base::testing::{assert_rule, with_root};

    fn assert_applies(source: &str, expected: &str) {
        let mut registry = Registry::new();
        with_root(source, |_, root| registry.collect(root));
        assert_rule(
            &ReplaceFetchAllMethodCall::with_registry(Arc::new(registry)),
            source,
            expected,
        );
    }

    #[test]
    fn renames_fetchall_and_fetcharray_on_a_connection() {
        assert_applies(
            r#"<?php
use Doctrine\DBAL\Connection;
class SomeClass
{
    public function run(Connection $connection)
    {
        $connection->fetchArray('sql', [], []);
        return $connection->fetchAll();
    }
}"#,
            r#"<?php
use Doctrine\DBAL\Connection;
class SomeClass
{
    public function run(Connection $connection)
    {
        $connection->fetchNumeric('sql', [], []);
        return $connection->fetchAllAssociative();
    }
}"#,
        );
    }

    #[test]
    fn renames_the_result_statement_fetches_by_their_fetch_mode() {
        assert_applies(
            r#"<?php
use Doctrine\DBAL\Driver\ResultStatement;
final class SomeClass
{
    public function run(ResultStatement $resultStatement)
    {
        $firstResult = $resultStatement->fetchAll();
        $columns = $resultStatement->fetchAll(\PDO::FETCH_COLUMN);
        $fetchAssoc = $resultStatement->fetchAll(\PDO::FETCH_ASSOC);
        $column = $resultStatement->fetchColumn();
    }
}"#,
            r#"<?php
use Doctrine\DBAL\Driver\ResultStatement;
final class SomeClass
{
    public function run(ResultStatement $resultStatement)
    {
        $firstResult = $resultStatement->fetchAll();
        $columns = $resultStatement->fetchFirstColumn();
        $fetchAssoc = $resultStatement->fetchAllAssociative();
        $column = $resultStatement->fetchOne();
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_receiver_of_unknown_type_untouched() {
        let source = r#"<?php
final class SomeClass
{
    public function run($connection)
    {
        return $connection->fetchAll();
    }
}"#;
        assert_applies(source, source);
    }
}
