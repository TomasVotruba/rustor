//! Replaces a call to `array_is_list()`, which PHP 8.1 added, with a closure
//! polyfill assigned before the statement - port of Rector's
//! DowngradeArrayIsListRector.
//!
//! Like Rector, the first call in a statement's own expressions is replaced; a
//! call guarded by `function_exists('array_is_list')` is left alone. A file
//! that already uses `$arrayIsListFunction` is left alone too.

use std::collections::HashSet;

use php_parser::ast::{Node, Vec};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::{node_id, top_expressions, top_expressions_mut, uses_variable, variable};
use rustor_base::rule::internal::funccall::{named, plain_string};
use rustor_base::rule::internal::nodewalk::{
    indentation, inspect, inspect_mut, leading_token, rewrite_statements, set_leading_trivia,
};
use rustor_base::rule::internal::snippet::parse_statements;
use rustor_base::rule::internal::tokens;

const VARIABLE_NAME: &str = "$arrayIsListFunction";

/// The closure Rector inlines, one line per entry.
const POLYFILL: &[&str] = &[
    "$arrayIsListFunction = function (array $array): bool {",
    "    if (function_exists('array_is_list')) {",
    "        return array_is_list($array);",
    "    }",
    "    if ($array === []) {",
    "        return true;",
    "    }",
    "    $current_key = 0;",
    "    foreach ($array as $key => $noop) {",
    "        if ($key !== $current_key) {",
    "            return false;",
    "        }",
    "        ++$current_key;",
    "    }",
    "    return true;",
    "};",
];

/// Downgrades `array_is_list()` to an inlined closure.
#[derive(Default)]
pub struct DowngradeArrayIsList;

impl Rule for DowngradeArrayIsList {
    fn name(&self) -> &'static str {
        "downgrade-array-is-list"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["array_is_list"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if uses_variable(root, VARIABLE_NAME) {
            return false;
        }
        let arena = context.arena;
        let mut guarded = guarded_calls(root);
        let mut changed = false;
        rewrite_statements(root, &mut |statements| {
            if !statements
                .iter()
                .any(|statement| first_call(statement, &guarded).is_some())
            {
                return;
            }
            let original = std::mem::replace(statements, Vec::new_in(arena));
            for mut statement in original {
                // like Rector, one polyfill for each call
                while let Some(call_id) = first_call(&statement, &guarded) {
                    let indent = indentation(&statement);
                    let Some(mut assignment) = polyfill_statement(arena, &indent) else {
                        break;
                    };
                    // the polyfill's own call is guarded by function_exists()
                    inspect(&assignment, &mut |node| {
                        if matches!(node, Node::ExprFunctionCall(_)) {
                            guarded.insert(node_id(node));
                        }
                        true
                    });
                    changed = true;
                    replace_function(arena, &mut statement, call_id);
                    if leading_token(&assignment).is_some()
                        && let Some(leading) = leading_token(&statement)
                    {
                        set_leading_trivia(arena, &mut assignment, leading.free_floating);
                        set_leading_trivia(arena, &mut statement, tokens::whitespace(arena, &format!("\n{indent}")));
                    }
                    statements.push(assignment);
                }
                statements.push(statement);
            }
        });
        changed
    }
}

fn polyfill_statement<'a>(arena: &'a php_parser::ast::Arena, indent: &str) -> Option<Node<'a>> {
    let mut statements = parse_statements(arena, &POLYFILL.join(&format!("\n{indent}")))?;
    if statements.len() != 1 {
        return None;
    }
    statements.pop()
}

/// Swaps the function name of the call for `$arrayIsListFunction`, keeping its
/// leading trivia.
fn replace_function<'a>(arena: &'a php_parser::ast::Arena, statement: &mut Node<'a>, call_id: usize) {
    for expression in top_expressions_mut(statement) {
        inspect_mut(expression, &mut |node| {
            if node_id(node) != call_id {
                return true;
            }
            if let Node::ExprFunctionCall(call) = node {
                let trivia = call
                    .function
                    .as_ref()
                    .and_then(leading_token)
                    .and_then(|leading| leading.free_floating);
                let mut function = variable(arena, VARIABLE_NAME);
                set_leading_trivia(arena, &mut function, trivia);
                call.function = Some(function);
            }
            false
        });
    }
}

/// The first unguarded one-argument `array_is_list()` call among the
/// statement's own expressions, outside nested functions, by node id.
fn first_call(statement: &Node<'_>, guarded: &HashSet<usize>) -> Option<usize> {
    let mut found = None;
    for expression in top_expressions(statement) {
        inspect(expression, &mut |node| {
            if found.is_some() {
                return false;
            }
            // like Rector, a call in an arrow function, which sees the variables of the statement's scope
            if matches!(node, Node::ExprClosure(_) | Node::StmtClass(_)) {
                return false;
            }
            if named(node, "array_is_list", 1).is_some() && !guarded.contains(&node_id(node)) {
                found = Some(node_id(node));
                return false;
            }
            true
        });
        if found.is_some() {
            return found;
        }
    }
    None
}

/// The calls inside an `if` checking `function_exists('array_is_list')`, by
/// node id.
fn guarded_calls(root: &Node<'_>) -> HashSet<usize> {
    let mut guarded = HashSet::new();
    inspect(root, &mut |node| {
        let Node::StmtIf(if_statement) = node else {
            return true;
        };
        if !if_statement.cond.as_ref().is_some_and(checks_function_exists) {
            return true;
        }
        if let Some(body) = &if_statement.stmt {
            inspect(body, &mut |child| {
                if matches!(child, Node::ExprFunctionCall(_)) {
                    guarded.insert(node_id(child));
                }
                true
            });
        }
        true
    });
    guarded
}

fn checks_function_exists(cond: &Node<'_>) -> bool {
    let mut found = false;
    inspect(cond, &mut |node| {
        let Some(call) = named(node, "function_exists", 1) else {
            return !found;
        };
        let value = match call.args.as_deref() {
            Some([Node::Argument(argument)]) => argument.expr.as_ref().and_then(plain_string),
            _ => None,
        };
        if value.is_some_and(|value| {
            value
                .strip_prefix('\\')
                .unwrap_or(value)
                .eq_ignore_ascii_case("array_is_list")
        }) {
            found = true;
        }
        !found
    });
    found
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeArrayIsList;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradeArrayIsList, Version::new(8, 4), source, expected);
    }

    #[test]
    fn top_level_expression() {
        check(
            "<?php

array_is_list([1 => 'apple', 'orange']);",
            "<?php

$arrayIsListFunction = function (array $array): bool {
    if (function_exists('array_is_list')) {
        return array_is_list($array);
    }
    if ($array === []) {
        return true;
    }
    $current_key = 0;
    foreach ($array as $key => $noop) {
        if ($key !== $current_key) {
            return false;
        }
        ++$current_key;
    }
    return true;
};
$arrayIsListFunction([1 => 'apple', 'orange']);",
        );
    }

    #[test]
    fn inside_if_condition() {
        check(
            "<?php

function insideIf($arguments)
{
    if (!\\array_is_list($arguments)) {
    }
}",
            "<?php

function insideIf($arguments)
{
    $arrayIsListFunction = function (array $array): bool {
        if (function_exists('array_is_list')) {
            return array_is_list($array);
        }
        if ($array === []) {
            return true;
        }
        $current_key = 0;
        foreach ($array as $key => $noop) {
            if ($key !== $current_key) {
                return false;
            }
            ++$current_key;
        }
        return true;
    };
    if (!$arrayIsListFunction($arguments)) {
    }
}",
        );
    }

    #[test]
    fn one_polyfill_for_each_call_in_an_arrow_function() {
        check(
            "<?php

return array_filter($items, fn($item) => array_is_list($item) && array_is_list($item[0]));",
            &format!(
                "<?php

{polyfill}
{polyfill}
return array_filter($items, fn($item) => $arrayIsListFunction($item) && $arrayIsListFunction($item[0]));",
                polyfill = super::POLYFILL.join("\n")
            ),
        );
    }

    #[test]
    fn skip_guarded_call_and_other_functions() {
        let source = "<?php

if (function_exists('array_is_list')) {
    return array_is_list($arguments);
}
strlen('test');";
        check(source, source);
    }
}
