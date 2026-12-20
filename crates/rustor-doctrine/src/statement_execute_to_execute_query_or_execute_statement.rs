//! Renames `execute()` on a DBAL Statement to `executeQuery()`, or to `executeStatement()` when its result is
//! unused and the statement was prepared from SQL that changes data or schema, a port of Rector's
//! StatementExecuteToExecuteQueryOrExecuteStatementRector.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::{is_first_class_callable, string_value};
use rustor_base::rule::internal::doctrine::{
    DBAL_CONNECTION_CLASS, DBAL_STATEMENT_CLASS, is_instance, is_method, node_address, rename_method_calls,
};
use rustor_base::rule::internal::localvalue::{assigned_values, assigned_values_in};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::scope::{self, Scope};
use rustor_base::rule::internal::types::Types;
use rustor_base::rule::internal::variablescope::has_hidden_access;

/// SQL keywords opening a statement that changes data or schema rather than reading rows.
const STATEMENT_KEYWORDS: [&str; 13] = [
    "INSERT", "UPDATE", "DELETE", "REPLACE", "MERGE", "CREATE", "ALTER", "DROP", "TRUNCATE", "RENAME", "GRANT",
    "REVOKE", "SET",
];

/// Renames execute() on a DBAL Statement.
#[derive(Default)]
pub struct StatementExecuteToExecuteQueryOrExecuteStatement {
    registry: Option<Arc<Registry>>,
}

impl StatementExecuteToExecuteQueryOrExecuteStatement {
    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(registry: Arc<Registry>) -> Self {
        StatementExecuteToExecuteQueryOrExecuteStatement {
            registry: Some(registry),
        }
    }
}

impl Rule for StatementExecuteToExecuteQueryOrExecuteStatement {
    fn name(&self) -> &'static str {
        "doctrine-statement-execute-to-execute-query-or-execute-statement"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut renamed = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = context.object_types(tree, self.registry.as_deref());
            let mut unused_results = HashSet::new();
            scope::walk(tree, &mut |node, scope| match node {
                Node::StmtExpression(statement) => {
                    if let Some(expr) = statement.expr.as_ref() {
                        unused_results.insert(node_address(expr));
                    }
                }
                Node::ExprMethodCall(call) if is_method(call, &["execute"]) => {
                    let Some(sql) = call
                        .var
                        .as_ref()
                        .and_then(|var| prepared_statement(&resolver, var, scope))
                    else {
                        return;
                    };
                    let address = node_address(node);
                    let name = if unused_results.contains(&address) && is_statement_sql(&sql) {
                        "executeStatement"
                    } else {
                        "executeQuery"
                    };
                    renamed.insert(address, name);
                }
                _ => {}
            });
        }
        if renamed.is_empty() {
            return false;
        }
        rename_method_calls(context.arena, root, &renamed);
        true
    }
}

/// The SQL literal a proven DBAL Statement was prepared from, empty when unknown.
fn prepared_statement<'t, 'a>(resolver: &Types<'_>, expr: &Node<'_>, scope: &Scope<'t, 'a>) -> Option<String> {
    if let Some(sql) = connection_prepare(resolver, expr, scope) {
        return Some(sql);
    }
    if is_instance(resolver, expr, scope, DBAL_STATEMENT_CLASS) {
        return Some(String::new());
    }
    let Node::ExprVariable(variable) = expr else {
        return None;
    };
    let name = identifier_name(variable.name.as_ref())?;
    let (values, written) = function_values(scope.function?, name)?;
    if written || values.is_empty() {
        return None;
    }
    let mut sql = String::new();
    for value in &values {
        sql = connection_prepare(resolver, value, scope)?;
    }
    if values.len() > 1 {
        sql.clear();
    }
    Some(sql)
}

/// Whether expr is a prepare() call on a proven DBAL Connection, with its SQL when that is a string literal.
fn connection_prepare<'t, 'a>(resolver: &Types<'_>, expr: &Node<'_>, scope: &Scope<'t, 'a>) -> Option<String> {
    let Node::ExprMethodCall(call) = expr else {
        return None;
    };
    if !is_method(call, &["prepare"])
        || !call
            .var
            .as_ref()
            .is_some_and(|expr| is_instance(resolver, expr, scope, DBAL_CONNECTION_CLASS))
    {
        return None;
    }
    let arguments = call.args.as_deref().unwrap_or_default();
    if is_first_class_callable(arguments) {
        return Some(String::new());
    }
    let Some(Node::Argument(argument)) = arguments.first() else {
        return Some(String::new());
    };
    let sql = argument.expr.as_ref().and_then(string_value).unwrap_or_default();
    Some(String::from_utf8_lossy(&sql).into_owned())
}

/// The values a local variable is assigned in the function it lives in, and whether it is written any other way;
/// none when it is also a parameter, imported into a closure, or the body hides access to it.
fn function_values<'t, 'a>(function: &'t Node<'a>, name: &str) -> Option<(Vec<&'t Node<'a>>, bool)> {
    let (parameters, result) = match function {
        Node::StmtClassMethod(method) => {
            let body = method.stmt.as_ref()?;
            if has_hidden_access(body) {
                return None;
            }
            (method.params.as_deref(), assigned_values(body, name))
        }
        Node::StmtFunction(declaration) => (
            declaration.params.as_deref(),
            statement_values(declaration.stmts.as_deref(), name)?,
        ),
        Node::ExprClosure(closure) => {
            if closure.uses.iter().flatten().any(|closure_use| {
                matches!(closure_use, Node::ExprClosureUse(used) if variable_name(used.var.as_ref()) == Some(name))
            }) {
                return None;
            }
            (
                closure.params.as_deref(),
                statement_values(closure.stmts.as_deref(), name)?,
            )
        }
        _ => return None,
    };
    let is_parameter = parameters.unwrap_or_default().iter().any(|parameter| {
        matches!(parameter, Node::Parameter(parameter) if variable_name(parameter.var.as_ref()) == Some(name))
    });
    (!is_parameter).then_some(result)
}

fn statement_values<'t, 'a>(statements: Option<&'t [Node<'a>]>, name: &str) -> Option<(Vec<&'t Node<'a>>, bool)> {
    let statements = statements.unwrap_or_default();
    if statements.iter().any(has_hidden_access) {
        return None;
    }
    Some(assigned_values_in(statements, name))
}

fn variable_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    match node {
        Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()),
        _ => None,
    }
}

/// Whether the SQL opens, past whitespace and parentheses, with a keyword that changes data or schema: matches
/// `^\s*\(*\s*(\w+)`.
fn is_statement_sql(sql: &str) -> bool {
    let is_space = |character: char| matches!(character, ' ' | '\t' | '\n' | '\r' | '\x0c');
    let rest = sql
        .trim_start_matches(is_space)
        .trim_start_matches('(')
        .trim_start_matches(is_space);
    let end = rest
        .find(|character: char| !(character.is_ascii_alphanumeric() || character == '_'))
        .unwrap_or(rest.len());
    let keyword = &rest[..end];
    !keyword.is_empty()
        && STATEMENT_KEYWORDS
            .iter()
            .any(|known| known.eq_ignore_ascii_case(keyword))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::StatementExecuteToExecuteQueryOrExecuteStatement;
    use rustor_base::classresolver::Registry;
    use rustor_base::testing::{assert_rule, with_root};

    fn assert_applies(source: &str, expected: &str) {
        let mut registry = Registry::new();
        with_root(source, |_, root| registry.collect(root));
        assert_rule(
            &StatementExecuteToExecuteQueryOrExecuteStatement::with_registry(Arc::new(registry)),
            source,
            expected,
        );
    }

    #[test]
    fn runs_a_data_changing_statement_with_an_unused_result_as_a_statement() {
        assert_applies(
            r#"<?php
use Doctrine\DBAL\Connection;
final class Writer
{
    public function run(Connection $connection)
    {
        $statement = $connection->prepare('UPDATE user SET name = ?');
        $statement->execute();

        $connection->prepare(' insert into log (message) values (?)')->execute();
    }
}"#,
            r#"<?php
use Doctrine\DBAL\Connection;
final class Writer
{
    public function run(Connection $connection)
    {
        $statement = $connection->prepare('UPDATE user SET name = ?');
        $statement->executeStatement();

        $connection->prepare(' insert into log (message) values (?)')->executeStatement();
    }
}"#,
        );
    }

    #[test]
    fn runs_a_select_an_unknown_sql_or_a_used_result_as_a_query() {
        assert_applies(
            r#"<?php
use Doctrine\DBAL\Connection;
final class Reader
{
    public function run(Connection $connection, string $sql)
    {
        $select = $connection->prepare('SELECT * FROM user');
        $select->execute();

        $unknown = $connection->prepare($sql);
        $unknown->execute();

        $delete = $connection->prepare('DELETE FROM user');
        $result = $delete->execute();
    }
}"#,
            r#"<?php
use Doctrine\DBAL\Connection;
final class Reader
{
    public function run(Connection $connection, string $sql)
    {
        $select = $connection->prepare('SELECT * FROM user');
        $select->executeQuery();

        $unknown = $connection->prepare($sql);
        $unknown->executeQuery();

        $delete = $connection->prepare('DELETE FROM user');
        $result = $delete->executeQuery();
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_driver_statement_and_an_unknown_receiver() {
        let source = r#"<?php
final class Skip
{
    public function run(\Doctrine\DBAL\Driver\Statement $driverStatement, $service)
    {
        $driverStatement->execute();
        $service->execute();
        $statement = $service->prepare('UPDATE user SET name = ?');
        $statement->execute();
    }
}"#;
        assert_applies(source, source);
    }
}
