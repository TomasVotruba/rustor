//! Removes statements that only call a configured function, a port of
//! Rector's RemoveFuncCallRector.

use std::collections::HashSet;

use php_parser::ast::Node;
use serde_json::Value;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funcname;
use rustor_base::rule::internal::nodewalk::{remove_statements, rewrite_statements};

/// Removes each `function(...);` statement calling a configured function.
#[derive(Default)]
pub struct RemoveFuncCall {
    /// Lowercased function names.
    removed_functions: HashSet<String>,
}

impl RemoveFuncCall {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads the list of function names to remove.
    pub fn configure(&mut self, configuration: &str) -> Result<(), String> {
        let functions: Vec<Value> = serde_json::from_str(configuration).map_err(|error| error.to_string())?;
        self.removed_functions.clear();
        for function in &functions {
            let function = function
                .as_str()
                .ok_or_else(|| format!("expected a function name, got {function}"))?;
            self.removed_functions
                .insert(function.strip_prefix('\\').unwrap_or(function).to_lowercase());
        }
        Ok(())
    }
}

impl Rule for RemoveFuncCall {
    fn name(&self) -> &'static str {
        "remove-func-call"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self.removed_functions.is_empty() {
            return false;
        }

        let mut removed_calls = HashSet::new();
        funcname::calls(root, &mut |call, name| {
            if self.removed_functions.contains(&name.to_lowercase()) {
                removed_calls.insert(std::ptr::from_ref(&call.attributes) as usize);
            }
        });
        if removed_calls.is_empty() {
            return false;
        }

        // only a call standing as its own statement goes; one inside a condition
        // or an assignment is kept
        let arena = context.arena;
        let mut changed = false;
        rewrite_statements(root, &mut |statements| {
            remove_statements(arena, statements, &mut |statement| {
                let remove = matches!(statement, Node::StmtExpression(expression)
                    if matches!(&expression.expr, Some(Node::ExprFunctionCall(call))
                        if removed_calls.contains(&(std::ptr::from_ref(&call.attributes) as usize))));
                changed |= remove;
                remove
            });
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::RemoveFuncCall;
    use rustor_base::testing::assert_rule;

    const CONFIGURATION: &str = r#"["var_dump", "Other\\dump"]"#;

    fn check(source: &str, expected: &str) {
        let mut rule = RemoveFuncCall::new();
        rule.configure(CONFIGURATION).expect("configuration");
        assert_rule(&rule, source, expected);
    }

    #[test]
    fn removes_a_call_standing_as_its_own_statement() {
        check(
            r#"<?php
namespace App;

class SomeAction
{
    public function run()
    {
        $x = 'something';
        var_dump($x);
        return $x;
    }
}"#,
            r#"<?php
namespace App;

class SomeAction
{
    public function run()
    {
        $x = 'something';
        return $x;
    }
}"#,
        );
    }

    #[test]
    fn matches_fully_qualified_and_case_insensitive_names_and_imports() {
        check(
            r#"<?php
namespace App;

use function Other\dump as d;

function run($x)
{
    \VAR_DUMP($x);
    d($x);
    return $x;
}"#,
            r#"<?php
namespace App;

use function Other\dump as d;

function run($x)
{
    return $x;
}"#,
        );
    }

    #[test]
    fn skips_a_call_inside_an_if_condition() {
        check(
            r#"<?php
if (var_dump('something')) {
    return true;
}"#,
            r#"<?php
if (var_dump('something')) {
    return true;
}"#,
        );
    }

    #[test]
    fn skips_a_call_that_is_part_of_an_expression() {
        check(r#"<?php $result = var_dump($x);"#, r#"<?php $result = var_dump($x);"#);
    }

    #[test]
    fn skips_other_functions_and_dynamic_calls() {
        check(
            r#"<?php print_r($x); $function($x); $this->var_dump($x);"#,
            r#"<?php print_r($x); $function($x); $this->var_dump($x);"#,
        );
    }

    #[test]
    fn apply_without_configuration() {
        let source = "<?php var_dump($x);";
        assert_rule(&RemoveFuncCall::new(), source, source);
    }
}
