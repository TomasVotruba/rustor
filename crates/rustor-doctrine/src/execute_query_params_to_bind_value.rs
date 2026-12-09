//! Moves the parameters DBAL 4 no longer takes in `Statement::executeQuery()`
//! and `executeStatement()` into `bindValue()` calls ahead of it.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Arena, ExprMethodCall, Node, Vec};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::{arguments, is_instance, is_method, remove_arguments};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{
    indentation, inspect, inspect_mut, leading_token, rewrite_statements, set_leading_trivia,
};
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::sideeffect;
use rustor_base::rule::internal::snippet;
use rustor_base::rule::internal::tokens;

const STATEMENT_CLASS: &str = "Doctrine\\DBAL\\Statement";

/// Turns `$result = $statement->executeQuery($params);` into a foreach binding
/// each parameter with bindValue(), followed by a bare executeQuery();
/// executeStatement() alike.
///
/// Beyond Rector it leaves alone a call whose receiver or parameters are not a
/// plain fetch, and a function that already names `$key` or `$parameter`.
#[derive(Default)]
pub struct ExecuteQueryParamsToBindValue {
    class_registry: Option<Arc<Registry>>,
}

impl ExecuteQueryParamsToBindValue {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        ExecuteQueryParamsToBindValue {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for ExecuteQueryParamsToBindValue {
    fn name(&self) -> &'static str {
        "doctrine-execute-query-params-to-bind-value"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut candidates = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                if !is_method(call, &["executeQuery", "executeStatement"]) {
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
                let (Some(var), Some(expr)) = (call.var.as_ref(), argument.expr.as_ref()) else {
                    return;
                };
                if !sideeffect::free(var) || !sideeffect::free(expr) {
                    return;
                }
                if names_loop_variables(scope.function.unwrap_or(tree))
                    || !is_instance(&resolver, var, scope, STATEMENT_CLASS)
                {
                    return;
                }
                candidates.insert(address(call));
            });
        }
        if candidates.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        rewrite_statements(root, &mut |statements| {
            let all = std::mem::replace(statements, Vec::new_in(arena));
            for mut statement in all {
                if matches!(statement, Node::StmtExpression(_))
                    && let Some((found, foreach)) = first_candidate(&statement, &candidates)
                        .and_then(|call| Some((address(call), bind_value_foreach(arena, call, &statement)?)))
                {
                    changed = true;
                    statements.push(foreach);
                    inspect_mut(&mut statement, &mut |node| {
                        if let Node::ExprMethodCall(call) = node
                            && address(call) == found
                        {
                            remove_arguments(call);
                            return false;
                        }
                        true
                    });
                    let indent = indentation(&statement);
                    let trivia = tokens::whitespace(arena, &format!("\n{indent}"));
                    set_leading_trivia(arena, &mut statement, trivia);
                }
                statements.push(statement);
            }
        });
        changed
    }
}

fn address(call: &ExprMethodCall<'_>) -> usize {
    std::ptr::from_ref(call) as usize
}

/// Whether the body spells `$key` or `$parameter`.
fn names_loop_variables(body: &Node<'_>) -> bool {
    let mut found = false;
    inspect(body, &mut |node| {
        if let Node::ExprVariable(variable) = node
            && matches!(identifier_name(variable.name.as_ref()), Some("$key" | "$parameter"))
        {
            found = true;
        }
        !found
    });
    found
}

/// The first matched call in the statement, outside nested functions and
/// classes.
fn first_candidate<'t, 'a>(statement: &'t Node<'a>, candidates: &HashSet<usize>) -> Option<&'t ExprMethodCall<'a>> {
    let mut found = None;
    inspect(statement, &mut |node| {
        if found.is_some() {
            return false;
        }
        match node {
            Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtClass(_) | Node::StmtFunction(_) => false,
            Node::ExprMethodCall(call) if candidates.contains(&address(call)) => {
                found = Some(&**call);
                false
            }
            _ => true,
        }
    });
    found
}

/// The foreach binding the call's parameters, taking the statement's leading
/// trivia.
fn bind_value_foreach<'a>(arena: &'a Arena, call: &ExprMethodCall<'a>, statement: &Node<'a>) -> Option<Node<'a>> {
    let indent = indentation(statement);
    let Some(Node::Argument(argument)) = call.args.as_deref().unwrap_or_default().first() else {
        return None;
    };
    let code = format!(
        "foreach ({} as $key => $parameter) {{\n{indent}    {}->bindValue(is_int($key) ? $key + 1 : $key, $parameter);\n{indent}}}",
        snippet::print(argument.expr.as_ref()?),
        snippet::print(call.var.as_ref()?),
    );
    let mut parsed = snippet::parse_statements(arena, &code)?;
    if parsed.len() != 1 {
        return None;
    }
    let mut foreach = parsed.pop()?;
    let leading = leading_token(statement)?;
    leading_token(&foreach)?;
    set_leading_trivia(arena, &mut foreach, leading.free_floating);
    Some(foreach)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{assert_rule, with_root};

    fn check(source: &str, expected: &str) {
        let mut registry = Registry::new();
        with_root(source, |_, root| registry.collect(root));
        assert_rule(
            &ExecuteQueryParamsToBindValue::with_registry(Arc::new(registry)),
            source,
            expected,
        );
    }

    #[test]
    fn moves_the_parameters_into_bindvalue_calls() {
        check(
            r#"<?php
use Doctrine\DBAL\Statement;
final class SomeFileWithExecute
{
    public function run(Statement $statement, array $params): void
    {
        $result = $statement->executeQuery($params);
    }
}"#,
            r#"<?php
use Doctrine\DBAL\Statement;
final class SomeFileWithExecute
{
    public function run(Statement $statement, array $params): void
    {
        foreach ($params as $key => $parameter) {
            $statement->bindValue(is_int($key) ? $key + 1 : $key, $parameter);
        }
        $result = $statement->executeQuery();
    }
}"#,
        );
    }

    #[test]
    fn moves_the_parameters_of_executestatement_into_bindvalue_calls() {
        check(
            r#"<?php
use Doctrine\DBAL\Statement;
final class SomeFileWithExecute
{
    public function run(Statement $statement, array $params): void
    {
        $affectedRows = $statement->executeStatement($params);
    }
}"#,
            r#"<?php
use Doctrine\DBAL\Statement;
final class SomeFileWithExecute
{
    public function run(Statement $statement, array $params): void
    {
        foreach ($params as $key => $parameter) {
            $statement->bindValue(is_int($key) ? $key + 1 : $key, $parameter);
        }
        $affectedRows = $statement->executeStatement();
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_call_without_parameters_untouched() {
        check(
            r#"<?php
use Doctrine\DBAL\Statement;
final class SkipNoParams
{
    public function run(Statement $statement, array $params): void
    {
        $result = $statement->executeQuery();
    }
}"#,
            r#"<?php
use Doctrine\DBAL\Statement;
final class SkipNoParams
{
    public function run(Statement $statement, array $params): void
    {
        $result = $statement->executeQuery();
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_function_already_naming_the_loop_variables_untouched() {
        check(
            r#"<?php
use Doctrine\DBAL\Statement;
final class SkipTakenNames
{
    public function run(Statement $statement, array $params, string $key): void
    {
        $result = $statement->executeQuery($params);
    }
}"#,
            r#"<?php
use Doctrine\DBAL\Statement;
final class SkipTakenNames
{
    public function run(Statement $statement, array $params, string $key): void
    {
        $result = $statement->executeQuery($params);
    }
}"#,
        );
    }

    #[test]
    fn leaves_parameters_built_by_a_call_untouched() {
        check(
            r#"<?php
use Doctrine\DBAL\Statement;
final class SkipCall
{
    public function run(Statement $statement): void
    {
        $result = $statement->executeQuery($this->params());
    }
}"#,
            r#"<?php
use Doctrine\DBAL\Statement;
final class SkipCall
{
    public function run(Statement $statement): void
    {
        $result = $statement->executeQuery($this->params());
    }
}"#,
        );
    }
}
