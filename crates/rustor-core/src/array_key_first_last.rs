//! Replaces `reset($items); $key = key($items);` with
//! `$key = array_key_first($items);`, and the `end()` twin with
//! `array_key_last()` (requires PHP 7.3+). Dropping the positioning call leaves
//! the internal pointer where it was, so a variable whose pointer is read
//! anywhere else in the file is left alone.

use std::collections::{HashMap, HashSet};

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{
    comment_text, inspect, inspect_mut, remove_statements, rewrite_statements,
};

/// The functions whose result depends on the internal pointer.
const POINTER_READERS: &[&str] = &["current", "pos", "key", "next", "prev", "each"];

/// Replaces a `reset()`/`end()` and `key()` pair with `array_key_first()`/`array_key_last()`.
#[derive(Default)]
pub struct ArrayKeyFirstLast {
    pub php_version: Option<Version>,
}

impl ArrayKeyFirstLast {
    pub fn new(php_version: Option<Version>) -> Self {
        ArrayKeyFirstLast { php_version }
    }
}

/// A `reset()`/`end()` statement and the `key()` calls reading the position it set.
struct Run {
    positioning: usize,
    new_name: &'static str,
    key_calls: Vec<usize>,
}

impl Rule for ArrayKeyFirstLast {
    fn name(&self) -> &'static str {
        "array-key-first-last"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 3)))
        {
            return false;
        }

        let mut runs_by_variable: HashMap<String, Vec<Run>> = HashMap::new();
        rewrite_statements(root, &mut |statements| {
            for index in 0..statements.len() {
                let Some((variable, new_name)) = positioning(&statements[index]) else {
                    continue;
                };
                if let Some(found) = collect_run(statements, index, &variable, new_name) {
                    runs_by_variable.entry(variable).or_default().push(found);
                }
            }
        });
        if runs_by_variable.is_empty() {
            return false;
        }

        let readers = pointer_reads(root);
        let mut removed = HashSet::new();
        let mut renamed = HashMap::new();
        for (variable, runs) in &runs_by_variable {
            let key_calls: usize = runs.iter().map(|found| found.key_calls.len()).sum();
            if readers.get(variable).copied().unwrap_or_default() != key_calls {
                continue;
            }
            for found in runs {
                removed.insert(found.positioning);
                for key_call in &found.key_calls {
                    renamed.insert(*key_call, found.new_name);
                }
            }
        }
        if removed.is_empty() {
            return false;
        }

        inspect_mut(root, &mut |node| {
            if let Some(new_name) = renamed.get(&address(node))
                && let Node::ExprFunctionCall(call) = node
            {
                funccall::rename(context.arena, call, new_name);
            }
            true
        });
        rewrite_statements(root, &mut |statements| {
            remove_statements(context.arena, statements, &mut |statement| {
                removed.contains(&address(statement))
            });
        });
        true
    }
}

/// Matches a `reset($items);` or `end($items);` statement on a plain variable,
/// returning the variable and the function its `key()` becomes.
fn positioning(statement: &Node<'_>) -> Option<(String, &'static str)> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    if !comment_text(statement).is_empty() {
        return None;
    }
    let expr = expression.expr.as_ref()?;
    let (call, new_name) = match funccall::named(expr, "reset", 1) {
        Some(call) => (call, "array_key_first"),
        None => (funccall::named(expr, "end", 1)?, "array_key_last"),
    };
    Some((variable_name(first_argument(&call.args)?)?, new_name))
}

/// Gathers the `key()` calls on variable in the statements following the one
/// at index, up to the next `reset()`/`end()` of it. The first of them must
/// call `key()`, and the variable may appear in them only as its argument.
fn collect_run(statements: &[Node<'_>], index: usize, variable: &str, new_name: &'static str) -> Option<Run> {
    let mut found = Run {
        positioning: address(&statements[index]),
        new_name,
        key_calls: Vec::new(),
    };
    for statement in &statements[index + 1..] {
        if positioning(statement).is_some_and(|(next, _)| next == variable) {
            break;
        }
        let key_calls = key_calls_only(statement, variable)?;
        if found.key_calls.is_empty() && key_calls.is_empty() {
            return None;
        }
        found.key_calls.extend(key_calls);
    }
    (!found.key_calls.is_empty()).then_some(found)
}

/// The `key()` calls on variable within a statement, or none when the
/// variable appears there any other way.
fn key_calls_only(statement: &Node<'_>, variable: &str) -> Option<Vec<usize>> {
    let mut key_calls = Vec::new();
    let mut clean = true;
    inspect(statement, &mut |node| {
        if !clean {
            return false;
        }
        if let Some(call) = funccall::named(node, "key", 1)
            && first_argument(&call.args)
                .and_then(variable_name)
                .is_some_and(|name| name == variable)
        {
            key_calls.push(address(node));
            return false;
        }
        if variable_name(node).is_some_and(|name| name == variable) {
            clean = false;
        }
        true
    });
    clean.then_some(key_calls)
}

/// Counts, per variable, the calls anywhere in the file that read its
/// internal pointer.
fn pointer_reads(root: &Node<'_>) -> HashMap<String, usize> {
    let mut reads = HashMap::new();
    inspect(root, &mut |node| {
        let Node::ExprFunctionCall(call) = node else {
            return true;
        };
        let Some(part) = funccall::single_name_part(call.function.as_ref()) else {
            return true;
        };
        let name = text(part.value);
        if !POINTER_READERS.iter().any(|reader| name.eq_ignore_ascii_case(reader)) {
            return true;
        }
        if let Some(name) = first_argument(&call.args).and_then(variable_name) {
            *reads.entry(name).or_default() += 1;
        }
        true
    });
    reads
}

fn first_argument<'t, 'a>(args: &'t Option<php_parser::ast::Vec<'a, Node<'a>>>) -> Option<&'t Node<'a>> {
    match args.as_deref()?.first()? {
        Node::Argument(argument) => argument.expr.as_ref(),
        _ => None,
    }
}

/// The name of a plain variable other than `$this`.
fn variable_name(node: &Node<'_>) -> Option<String> {
    let Node::ExprVariable(variable) = node else {
        return None;
    };
    let Some(Node::Identifier(identifier)) = &variable.name else {
        return None;
    };
    let name = text(identifier.value);
    (name != "$this").then(|| name.to_string())
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn replaces_reset_and_key() {
        assert_rule(
            &ArrayKeyFirstLast::default(),
            "<?php function first($items) {\n    reset($items);\n    return key($items);\n}",
            "<?php function first($items) {\n    return array_key_first($items);\n}",
        );
    }

    #[test]
    fn replaces_end_and_key() {
        assert_rule(
            &ArrayKeyFirstLast::default(),
            "<?php function last($items) {\n    $items = [1, 2];\n    end($items);\n    $lastKey = key($items);\n}",
            "<?php function last($items) {\n    $items = [1, 2];\n    $lastKey = array_key_last($items);\n}",
        );
    }

    #[test]
    fn replaces_every_key_up_to_the_next_positioning_call() {
        assert_rule(
            &ArrayKeyFirstLast::default(),
            "<?php function both($items) {\n    reset($items);\n    echo key($items);\n    echo key($items);\n    echo 1;\n    end($items);\n    echo key($items);\n}",
            "<?php function both($items) {\n    echo array_key_first($items);\n    echo array_key_first($items);\n    echo 1;\n    echo array_key_last($items);\n}",
        );
    }

    #[test]
    fn leaves_a_pointer_moved_later_untouched() {
        let source = "<?php function walk($items) {\n    end($items);\n    $key = key($items);\n    while ($key !== null) {\n        prev($items);\n        $key = key($items);\n    }\n}";
        assert_rule(&ArrayKeyFirstLast::default(), source, source);
    }

    #[test]
    fn leaves_a_pointer_read_by_current_untouched() {
        let source =
            "<?php function run($items) {\n    reset($items);\n    $key = key($items);\n    return current($items);\n}";
        assert_rule(&ArrayKeyFirstLast::default(), source, source);
    }

    #[test]
    fn leaves_a_key_of_another_variable_untouched() {
        let source = "<?php function run($items, $other) {\n    reset($items);\n    $key = key($other);\n}";
        assert_rule(&ArrayKeyFirstLast::default(), source, source);
    }

    #[test]
    fn leaves_an_array_changed_in_between_untouched() {
        let source = "<?php function run($items) {\n    end($items);\n    $items = [];\n    $key = key($items);\n}";
        assert_rule(&ArrayKeyFirstLast::default(), source, source);
    }

    #[test]
    fn leaves_an_assigned_reset_untouched() {
        let source = "<?php function run($items) {\n    $first = reset($items);\n    $key = key($items);\n}";
        assert_rule(&ArrayKeyFirstLast::default(), source, source);
    }

    #[test]
    fn leaves_another_sorting_call_untouched() {
        let source = "<?php function run($items) {\n    ksort($items);\n    key($items);\n}";
        assert_rule(&ArrayKeyFirstLast::default(), source, source);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php function first($items) {\n    reset($items);\n    return key($items);\n}";
        assert_rule(&ArrayKeyFirstLast::new(Some(Version::new(7, 2))), source, source);
    }
}
