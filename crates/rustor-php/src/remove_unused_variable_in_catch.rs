//! Drops the variable of a `catch (E $e)` when nothing in the same function
//! or global scope reads it, leaving the PHP 8.0 `catch (E)` form. Another catch setting
//! the same variable reads its own exception. A scope reaching variables by a
//! runtime name keeps every one.

use std::collections::HashSet;

use php_parser::ast::{ExprFunctionCall, Node, StmtCatch};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall::single_name_part;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, leading_token};

/// Removes the unread variable of a catch.
#[derive(Default)]
pub struct RemoveUnusedVariableInCatch {
    php_version: Option<Version>,
}

impl RemoveUnusedVariableInCatch {
    pub fn new(php_version: Option<Version>) -> Self {
        RemoveUnusedVariableInCatch { php_version }
    }
}

impl Rule for RemoveUnusedVariableInCatch {
    fn name(&self) -> &'static str {
        "remove-unused-variable-in-catch"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["catch"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, _context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 0)))
        {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if matches!(
                node,
                Node::Root(_) | Node::StmtFunction(_) | Node::StmtClassMethod(_) | Node::ExprClosure(_)
            ) {
                changed |= process_scope(node);
            }
            true
        });
        changed
    }
}

/// Drops the variable of every catch in the scope whose name is never read
/// within it. Returns whether it dropped any.
fn process_scope(scope: &mut Node<'_>) -> bool {
    let removable = removable_catches(scope);
    if removable.is_empty() {
        return false;
    }
    let mut changed = false;
    inspect_mut(scope, &mut |node| {
        if let Node::StmtCatch(catch) = node
            && removable.contains(&(&**catch as *const StmtCatch<'_> as usize))
        {
            changed |= catch.var.take().is_some();
        }
        true
    });
    changed
}

/// The addresses of the catches whose variable the scope never reads.
fn removable_catches(scope: &Node<'_>) -> HashSet<usize> {
    let mut caught_vars = HashSet::new();
    let mut catches = Vec::new();
    inspect(scope, &mut |node| {
        if let Node::StmtCatch(catch) = node
            && let Some(variable) = catch.var.as_ref()
            && let Some(name) = caught_name(catch)
        {
            caught_vars.insert(variable as *const Node<'_> as usize);
            catches.push((&**catch, name, variable));
        }
        true
    });
    catches
        .into_iter()
        .filter(|(catch, name, variable)| !has_comment(variable) && !is_read(scope, catch, name, &caught_vars))
        .map(|(catch, _, _)| catch as *const StmtCatch<'_> as usize)
        .collect()
}

/// Whether the scope may read the variable the catch sets.
fn is_read<'a>(scope: &Node<'a>, catch: &StmtCatch<'a>, name: &str, caught_vars: &HashSet<usize>) -> bool {
    let mut read = false;
    inspect(scope, &mut |node| {
        if read {
            return false;
        }
        match node {
            // sets the variable itself, so a read inside never gets the exception of the given catch
            Node::StmtCatch(other) if caught_name(other) == Some(name) && !contains(node, catch) => return false,
            Node::ExprVariable(variable) if !caught_vars.contains(&(node as *const Node<'_> as usize)) => {
                read = identifier_name(variable.name.as_ref()).is_none_or(|read_name| read_name == name);
            }
            Node::ExprFunctionCall(call) => read = call_reads(call, name),
            Node::ExprEval(_)
            | Node::ExprInclude(_)
            | Node::ExprIncludeOnce(_)
            | Node::ExprRequire(_)
            | Node::ExprRequireOnce(_) => read = true,
            _ => {}
        }
        !read
    });
    read
}

/// Whether a function call may read the variable by its runtime name.
fn call_reads(call: &ExprFunctionCall<'_>, name: &str) -> bool {
    let function = single_name_part(call.function.as_ref())
        .map(|part| text(part.value).to_lowercase())
        .unwrap_or_default();
    match function.as_str() {
        "compact" => compacted_names(call).is_none_or(|names| names.contains(&name.trim_start_matches('$'))),
        "extract" | "get_defined_vars" => true,
        // given a result array, it writes no local variable
        "parse_str" => call.args.as_ref().is_none_or(|args| args.len() < 2),
        _ => false,
    }
}

fn contains<'a>(node: &Node<'a>, catch: &StmtCatch<'a>) -> bool {
    let mut found = false;
    inspect(node, &mut |node| {
        found |= matches!(node, Node::StmtCatch(inner) if std::ptr::eq(&**inner, catch));
        !found
    });
    found
}

fn caught_name<'a>(catch: &StmtCatch<'a>) -> Option<&'a str> {
    match catch.var.as_ref() {
        Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()),
        _ => None,
    }
}

fn has_comment(variable: &Node<'_>) -> bool {
    leading_token(variable).is_none_or(|leading| {
        leading
            .free_floating
            .unwrap_or_default()
            .iter()
            .any(|trivia| trivia.id == TokenId::T_COMMENT || trivia.id == TokenId::T_DOC_COMMENT)
    })
}

/// The variables a `compact()` call reads, when all its arguments are plain strings.
fn compacted_names<'a>(call: &ExprFunctionCall<'a>) -> Option<Vec<&'a str>> {
    call.args
        .iter()
        .flatten()
        .map(|argument| match argument {
            Node::Argument(argument) => match &argument.expr {
                Some(Node::ScalarString(string)) => {
                    let name = text(string.value).trim_matches(['\'', '"']);
                    name.bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
                        .then_some(name)
                }
                _ => None,
            },
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn assert_case(source: &str, expected: &str) {
        assert_rule(&RemoveUnusedVariableInCatch::default(), source, expected);
    }

    #[test]
    fn removes_an_unused_caught_variable() {
        assert_case(
            "<?php function run() { try { work(); } catch (Throwable $exception) { retry(); } }",
            "<?php function run() { try { work(); } catch (Throwable) { retry(); } }",
        );
    }

    #[test]
    fn removes_the_variable_of_a_multi_catch() {
        assert_case(
            "<?php function run() { try { work(); } catch (A | B $exception) {} }",
            "<?php function run() { try { work(); } catch (A | B) {} }",
        );
    }

    #[test]
    fn removes_inside_a_closure_judged_by_its_own_scope() {
        assert_case(
            "<?php function run($exception) { return function () { try { work(); } catch (E $exception) {} }; }",
            "<?php function run($exception) { return function () { try { work(); } catch (E) {} }; }",
        );
    }

    #[test]
    fn keeps_a_variable_read_inside_the_catch() {
        let source = "<?php function run() { try { work(); } catch (E $exception) { log($exception); } }";
        assert_case(source, source);
    }

    #[test]
    fn keeps_a_variable_read_after_the_try() {
        let source = "<?php function run() { try { work(); } catch (E $exception) {} report($exception); }";
        assert_case(source, source);
    }

    #[test]
    fn keeps_a_variable_read_in_finally() {
        let source = "<?php function run() { try { work(); } catch (E $exception) {} finally { if (! isset($exception)) { done(); } } }";
        assert_case(source, source);
    }

    #[test]
    fn keeps_a_variable_assigned_before_the_try() {
        let source = "<?php function run() { $exception = null; try { work(); } catch (E $exception) {} }";
        assert_case(source, source);
    }

    #[test]
    fn keeps_a_variable_read_after_the_enclosing_loop() {
        let source = "<?php function run($items) { $exception = null; foreach ($items as $item) { try { work($item); } catch (E $exception) {} } if ($exception !== null) { throw $exception; } }";
        assert_case(source, source);
    }

    #[test]
    fn keeps_a_variable_when_the_scope_uses_compact() {
        let source = "<?php function run() { try { work(); } catch (E $exception) { log(compact('exception')); } }";
        assert_case(source, source);
    }

    #[test]
    fn removes_a_variable_a_compact_does_not_name() {
        assert_case(
            "<?php function run($a) { try { work(); } catch (E $exception) { log(compact('a', \"b\")); } }",
            "<?php function run($a) { try { work(); } catch (E) { log(compact('a', \"b\")); } }",
        );
        let source = "<?php function run($a) { try { work(); } catch (E $exception) { log(compact($a)); } }";
        assert_case(source, source);
    }

    #[test]
    fn keeps_a_variable_when_the_scope_uses_a_variable_variable() {
        let source = "<?php function run($name) { try { work(); } catch (E $exception) { log($$name); } }";
        assert_case(source, source);
    }

    #[test]
    fn removes_a_variable_only_another_catch_reads() {
        assert_case(
            "<?php function run() { try { work(); } catch (A $e) { log($e); } try { work(); } catch (B $e) {} }",
            "<?php function run() { try { work(); } catch (A $e) { log($e); } try { work(); } catch (B) {} }",
        );
        assert_case(
            "<?php function run() { try { work(); } catch (A $e) {} catch (B $e) { log($e); } }",
            "<?php function run() { try { work(); } catch (A) {} catch (B $e) { log($e); } }",
        );
    }

    #[test]
    fn removes_a_variable_of_a_catch_in_the_try_of_a_reading_catch() {
        assert_case(
            "<?php function run() { try { try { work(); } catch (A $e) {} } catch (B $e) { log($e); } }",
            "<?php function run() { try { try { work(); } catch (A) {} } catch (B $e) { log($e); } }",
        );
    }

    #[test]
    fn removes_a_variable_only_a_catch_nested_inside_reads() {
        assert_case(
            "<?php function run() { try { work(); } catch (A $e) { try { retry(); } catch (B $e) { log($e); } } }",
            "<?php function run() { try { work(); } catch (A) { try { retry(); } catch (B $e) { log($e); } } }",
        );
    }

    #[test]
    fn keeps_a_variable_the_enclosing_catch_reads_later() {
        let source =
            "<?php function run() { try { work(); } catch (A $e) { try { retry(); } catch (B $e) {} log($e); } }";
        assert_case(source, source);
    }

    #[test]
    fn removes_a_variable_next_to_parse_str_with_a_result() {
        assert_case(
            "<?php function run($query) { try { parse_str($query, $params); } catch (E $e) {} }",
            "<?php function run($query) { try { parse_str($query, $params); } catch (E) {} }",
        );
        let source = "<?php function run($query) { try { parse_str($query); } catch (E $e) {} }";
        assert_case(source, source);
    }

    #[test]
    fn removes_a_variable_outside_a_function() {
        assert_case(
            "<?php try { work(); } catch (E $exception) {}",
            "<?php try { work(); } catch (E) {}",
        );
        assert_case(
            "<?php namespace App; try { work(); } catch (E $exception) {}",
            "<?php namespace App; try { work(); } catch (E) {}",
        );
    }

    #[test]
    fn keeps_a_global_variable_read_later_or_by_an_included_file() {
        for source in [
            "<?php try { work(); } catch (E $exception) {} echo $exception;",
            "<?php try { work(); } catch (E $exception) {} require 'error.php';",
            "<?php try { work(); } catch (E $exception) {} function run() { global $exception; }",
        ] {
            assert_case(source, source);
        }
    }

    #[test]
    fn keeps_a_variable_next_to_get_defined_vars_or_eval() {
        for source in [
            "<?php function run() { try { work(); } catch (E $exception) { return get_defined_vars(); } }",
            "<?php function run() { try { work(); } catch (E $exception) { eval('log($exception);'); } }",
        ] {
            assert_case(source, source);
        }
    }

    #[test]
    fn keeps_a_variable_with_a_comment() {
        let source = "<?php function run() { try { work(); } catch (E /* why */ $exception) {} }";
        assert_case(source, source);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php function run() { try { work(); } catch (E $exception) {} }";
        assert_rule(
            &RemoveUnusedVariableInCatch::new(Some(Version::new(7, 4))),
            source,
            source,
        );
    }
}
