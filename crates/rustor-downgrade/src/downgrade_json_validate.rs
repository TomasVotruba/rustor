//! Replaces a PHP 8.3 `json_validate()` call with a call to a closure that polyfills it, assigned just before the
//! statement.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Node, Vec};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::{
    counted_name, global_call, node_id, scopes, statements_replacing, top_expressions, variable, variable_names,
};
use rustor_base::rule::internal::funccall::{plain_string, single_name_part};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{
    indentation, inspect, inspect_mut, leading_token, rewrite_statements, set_leading_trivia,
};
use rustor_base::rule::internal::tokens;

/// The closure Rector inlines, as it prints it.
const POLYFILL: &str = r"function (string $json, int $depth = 512, int $flags = 0) {
    if (function_exists('json_validate')) {
        return json_validate($json, $depth, $flags);
    }
    $maxDepth = 0x7fffffff;
    if (0 !== $flags && \defined('JSON_INVALID_UTF8_IGNORE') && \JSON_INVALID_UTF8_IGNORE !== $flags) {
        throw new \ValueError('json_validate(): Argument #3 ($flags) must be a valid flag (allowed flags: JSON_INVALID_UTF8_IGNORE)');
    }
    if ($depth <= 0) {
        throw new \ValueError('json_validate(): Argument #2 ($depth) must be greater than 0');
    }
    if ($depth > $maxDepth) {
        throw new \ValueError(sprintf('json_validate(): Argument #2 ($depth) must be less than %d', $maxDepth));
    }
    json_decode($json, true, $depth, $flags);
    return \JSON_ERROR_NONE === json_last_error();
}";

/// Replaces `echo json_validate($json);` with `$jsonValidate = function (...) {...}; echo $jsonValidate($json);`.
#[derive(Default)]
pub struct DowngradeJsonValidate;

/// The variable a statement's polyfill goes to and the calls it replaces, by node id.
struct Plan {
    name: String,
    calls: HashSet<usize>,
}

impl Rule for DowngradeJsonValidate {
    fn name(&self) -> &'static str {
        "downgrade-json-validate"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["json_validate"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let plans = plans(root);
        if plans.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        rewrite_statements(root, &mut |statements| {
            if !statements
                .iter()
                .any(|statement| plans.contains_key(&node_id(statement)))
            {
                return;
            }
            let original = std::mem::replace(statements, Vec::new_in(arena));
            for mut statement in original {
                let Some(plan) = plans.get(&node_id(&statement)) else {
                    statements.push(statement);
                    continue;
                };
                let Some(assignment) =
                    statements_replacing(arena, &format!("{} = {POLYFILL};\n", plan.name), &statement)
                else {
                    statements.push(statement);
                    continue;
                };
                let Some(mut assignment) = assignment.into_iter().next() else {
                    statements.push(statement);
                    continue;
                };
                changed = true;
                inspect_mut(&mut statement, &mut |node| {
                    if !plan.calls.contains(&node_id(node)) {
                        return true;
                    }
                    if let Node::ExprFunctionCall(call) = node {
                        let trivia = call
                            .function
                            .as_ref()
                            .and_then(leading_token)
                            .and_then(|leading| leading.free_floating);
                        let mut function = variable(arena, &plan.name);
                        set_leading_trivia(arena, &mut function, trivia);
                        call.function = Some(function);
                    }
                    true
                });
                if let Some(leading) = leading_token(&statement) {
                    let indent = indentation(&statement);
                    set_leading_trivia(arena, &mut assignment, leading.free_floating);
                    set_leading_trivia(arena, &mut statement, tokens::whitespace(arena, &format!("\n{indent}")));
                }
                statements.push(assignment);
                statements.push(statement);
            }
        });
        changed
    }
}

/// Decides, on the tree as it is, the polyfill of every statement with `json_validate()` calls, by node id. Each
/// scope numbers its variable against the names it uses.
fn plans(root: &Node<'_>) -> HashMap<usize, Plan> {
    let scopes = scopes(root);
    let guarded = guarded_nodes(root);
    let mut names: HashMap<usize, HashSet<String>> = HashMap::new();
    let mut plans = HashMap::new();
    inspect(root, &mut |statement| {
        let calls = validate_calls(statement, &guarded);
        if calls.is_empty() {
            return true;
        }
        let Some(scope) = scopes.get(&node_id(statement)) else {
            return true;
        };
        let taken = names.entry(node_id(scope)).or_insert_with(|| variable_names(scope));
        let name = counted_name("jsonValidate", taken);
        plans.insert(node_id(statement), Plan { name, calls });
        true
    });
    plans
}

/// The `json_validate()` calls a statement evaluates in its own scope: in the expression of an expression
/// statement, return or echo, or in the head of a control structure - never in its body, whose statements are
/// visited on their own.
fn validate_calls(statement: &Node<'_>, guarded: &HashSet<usize>) -> HashSet<usize> {
    let mut calls = HashSet::new();
    let mut parts = top_expressions(statement);
    if let Node::StmtSwitch(switch) = statement {
        for case in switch.cases.iter().flatten() {
            if let Node::StmtCase(case) = case {
                parts.extend(case.cond.iter());
            }
        }
    }
    for part in parts {
        inspect(part, &mut |node| {
            // like Rector, a call in an arrow function, which sees the variables of the statement's scope
            if matches!(node, Node::ExprClosure(_) | Node::StmtClass(_)) {
                return false;
            }
            if is_validate_call(node) && !guarded.contains(&node_id(node)) {
                calls.insert(node_id(node));
            }
            true
        });
    }
    calls
}

/// Whether the node is `json_validate()` with at least one argument, a first class callable among them.
fn is_validate_call(node: &Node<'_>) -> bool {
    let Node::ExprFunctionCall(call) = node else {
        return false;
    };
    if call.args.as_ref().is_none_or(|args| args.is_empty()) {
        return false;
    }
    single_name_part(call.function.as_ref()).is_some_and(|part| text(part.value).eq_ignore_ascii_case("json_validate"))
}

/// The nodes, by node id, that only run once `function_exists('json_validate')` held: an if body, the true branch
/// of a ternary, the right of an `&&`.
fn guarded_nodes(root: &Node<'_>) -> HashSet<usize> {
    let mut guarded = HashSet::new();
    let mut mark = |node: Option<&Node<'_>>| {
        if let Some(node) = node {
            inspect(node, &mut |inner| {
                guarded.insert(node_id(inner));
                true
            });
        }
    };
    inspect(root, &mut |node| {
        match node {
            Node::StmtIf(typed) if typed.cond.as_ref().is_some_and(checks_existence) => mark(typed.stmt.as_ref()),
            Node::ExprTernary(typed) if typed.cond.as_ref().is_some_and(checks_existence) => {
                mark(typed.if_true.as_ref())
            }
            Node::ExprBinaryBooleanAnd(typed) if typed.left.as_ref().is_some_and(checks_existence) => {
                mark(typed.right.as_ref())
            }
            Node::ExprBinaryLogicalAnd(typed) if typed.left.as_ref().is_some_and(checks_existence) => {
                mark(typed.right.as_ref())
            }
            _ => {}
        }
        true
    });
    guarded
}

fn checks_existence(condition: &Node<'_>) -> bool {
    let mut found = false;
    inspect(condition, &mut |node| {
        if let Some((call, _)) = global_call(node, &["function_exists"])
            && let Some([Node::Argument(argument)]) = call.args.as_deref()
            && let Some(name) = argument.expr.as_ref().and_then(plain_string)
            && name
                .strip_prefix('\\')
                .unwrap_or(name)
                .eq_ignore_ascii_case("json_validate")
        {
            found = true;
        }
        !found
    });
    found
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeJsonValidate;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradeJsonValidate, Version::new(8, 5), source, expected);
    }

    #[test]
    fn polyfills_a_call_in_an_echo() {
        check(
            r"<?php
function run($json)
{
    echo (int) json_validate($json);
}",
            r"<?php
function run($json)
{
    $jsonValidate = function (string $json, int $depth = 512, int $flags = 0) {
        if (function_exists('json_validate')) {
            return json_validate($json, $depth, $flags);
        }
        $maxDepth = 0x7fffffff;
        if (0 !== $flags && \defined('JSON_INVALID_UTF8_IGNORE') && \JSON_INVALID_UTF8_IGNORE !== $flags) {
            throw new \ValueError('json_validate(): Argument #3 ($flags) must be a valid flag (allowed flags: JSON_INVALID_UTF8_IGNORE)');
        }
        if ($depth <= 0) {
            throw new \ValueError('json_validate(): Argument #2 ($depth) must be greater than 0');
        }
        if ($depth > $maxDepth) {
            throw new \ValueError(sprintf('json_validate(): Argument #2 ($depth) must be less than %d', $maxDepth));
        }
        json_decode($json, true, $depth, $flags);
        return \JSON_ERROR_NONE === json_last_error();
    };
    echo (int) $jsonValidate($json);
}",
        );
    }

    #[test]
    fn polyfills_a_first_class_callable() {
        check(
            r"<?php
function run($json)
{
    echo (int) json_validate(...)($json);
}",
            r"<?php
function run($json)
{
    $jsonValidate = function (string $json, int $depth = 512, int $flags = 0) {
        if (function_exists('json_validate')) {
            return json_validate($json, $depth, $flags);
        }
        $maxDepth = 0x7fffffff;
        if (0 !== $flags && \defined('JSON_INVALID_UTF8_IGNORE') && \JSON_INVALID_UTF8_IGNORE !== $flags) {
            throw new \ValueError('json_validate(): Argument #3 ($flags) must be a valid flag (allowed flags: JSON_INVALID_UTF8_IGNORE)');
        }
        if ($depth <= 0) {
            throw new \ValueError('json_validate(): Argument #2 ($depth) must be greater than 0');
        }
        if ($depth > $maxDepth) {
            throw new \ValueError(sprintf('json_validate(): Argument #2 ($depth) must be less than %d', $maxDepth));
        }
        json_decode($json, true, $depth, $flags);
        return \JSON_ERROR_NONE === json_last_error();
    };
    echo (int) $jsonValidate(...)($json);
}",
        );
    }

    #[test]
    fn polyfills_a_call_in_an_if_condition() {
        check(
            r"<?php
function run($json)
{
    if (json_validate($json)) {
        return 1;
    }
}",
            r"<?php
function run($json)
{
    $jsonValidate = function (string $json, int $depth = 512, int $flags = 0) {
        if (function_exists('json_validate')) {
            return json_validate($json, $depth, $flags);
        }
        $maxDepth = 0x7fffffff;
        if (0 !== $flags && \defined('JSON_INVALID_UTF8_IGNORE') && \JSON_INVALID_UTF8_IGNORE !== $flags) {
            throw new \ValueError('json_validate(): Argument #3 ($flags) must be a valid flag (allowed flags: JSON_INVALID_UTF8_IGNORE)');
        }
        if ($depth <= 0) {
            throw new \ValueError('json_validate(): Argument #2 ($depth) must be greater than 0');
        }
        if ($depth > $maxDepth) {
            throw new \ValueError(sprintf('json_validate(): Argument #2 ($depth) must be less than %d', $maxDepth));
        }
        json_decode($json, true, $depth, $flags);
        return \JSON_ERROR_NONE === json_last_error();
    };
    if ($jsonValidate($json)) {
        return 1;
    }
}",
        );
    }

    #[test]
    fn skips_a_call_guarded_by_function_exists() {
        let source = r"<?php
function run($json)
{
    if (function_exists('json_validate')) {
        return json_validate($json);
    }
}";
        check(source, source);
    }

    #[test]
    fn polyfills_a_call_inside_an_arrow_function_before_the_statement() {
        check(
            r"<?php
function run($json)
{
    return fn($value) => json_validate($value);
}",
            r"<?php
function run($json)
{
    $jsonValidate = function (string $json, int $depth = 512, int $flags = 0) {
        if (function_exists('json_validate')) {
            return json_validate($json, $depth, $flags);
        }
        $maxDepth = 0x7fffffff;
        if (0 !== $flags && \defined('JSON_INVALID_UTF8_IGNORE') && \JSON_INVALID_UTF8_IGNORE !== $flags) {
            throw new \ValueError('json_validate(): Argument #3 ($flags) must be a valid flag (allowed flags: JSON_INVALID_UTF8_IGNORE)');
        }
        if ($depth <= 0) {
            throw new \ValueError('json_validate(): Argument #2 ($depth) must be greater than 0');
        }
        if ($depth > $maxDepth) {
            throw new \ValueError(sprintf('json_validate(): Argument #2 ($depth) must be less than %d', $maxDepth));
        }
        json_decode($json, true, $depth, $flags);
        return \JSON_ERROR_NONE === json_last_error();
    };
    return fn($value) => $jsonValidate($value);
}",
        );
    }

    #[test]
    fn skips_another_function() {
        let source = r"<?php
function run($json)
{
    echo strlen($json);
}";
        check(source, source);
    }
}
