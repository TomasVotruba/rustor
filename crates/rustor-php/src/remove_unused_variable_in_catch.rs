//! Drops the variable of a `catch (E $e)` when nothing in the same function
//! scope reads it, leaving the PHP 8.0 `catch (E)` form. A scope reaching
//! variables by a runtime name keeps every one, and code outside a function is
//! left alone.

use std::collections::{HashMap, HashSet};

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
                Node::StmtFunction(_) | Node::StmtClassMethod(_) | Node::ExprClosure(_)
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
    let mut read_count: HashMap<&str, usize> = HashMap::new();
    let mut compacted: HashSet<&str> = HashSet::new();
    let mut dynamic_access = false;
    inspect(scope, &mut |node| {
        match node {
            Node::ExprFunctionCall(call) => {
                let function = single_name_part(call.function.as_ref())
                    .map(|part| text(part.value).to_lowercase())
                    .unwrap_or_default();
                match function.as_str() {
                    "compact" => match compacted_names(call) {
                        Some(names) => compacted.extend(names),
                        None => dynamic_access = true,
                    },
                    "extract" | "get_defined_vars" | "parse_str" => dynamic_access = true,
                    _ => {}
                }
            }
            Node::ExprEval(_)
            | Node::ExprInclude(_)
            | Node::ExprIncludeOnce(_)
            | Node::ExprRequire(_)
            | Node::ExprRequireOnce(_) => dynamic_access = true,
            Node::StmtCatch(catch) => {
                if let Some(variable @ Node::ExprVariable(expr_variable)) = catch.var.as_ref()
                    && let Some(name) = identifier_name(expr_variable.name.as_ref())
                {
                    caught_vars.insert(variable as *const Node<'_> as usize);
                    catches.push((&**catch as *const StmtCatch<'_> as usize, name, variable));
                }
            }
            Node::ExprVariable(variable) if !caught_vars.contains(&(node as *const Node<'_> as usize)) => {
                match identifier_name(variable.name.as_ref()) {
                    Some(name) => *read_count.entry(name).or_default() += 1,
                    None => dynamic_access = true,
                }
            }
            _ => {}
        }
        true
    });
    if dynamic_access {
        return HashSet::new();
    }
    catches
        .into_iter()
        .filter(|(_, name, variable)| {
            read_count.get(name).copied().unwrap_or_default() == 0
                && !compacted.contains(name.trim_start_matches('$'))
                && leading_token(variable).is_some_and(|leading| {
                    !leading
                        .free_floating
                        .unwrap_or_default()
                        .iter()
                        .any(|trivia| trivia.id == TokenId::T_COMMENT || trivia.id == TokenId::T_DOC_COMMENT)
                })
        })
        .map(|(address, _, _)| address)
        .collect()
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
    fn keeps_a_variable_outside_a_function() {
        let source = "<?php try { work(); } catch (E $exception) {}";
        assert_case(source, source);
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
