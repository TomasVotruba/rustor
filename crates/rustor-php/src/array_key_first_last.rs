//! Replaces `reset($items); $key = key($items);` with `$key = array_key_first($items);`, and the `end()` twin with
//! `array_key_last()` (requires PHP 7.3+), as Rector's ArrayKeyFirstLastRector does. The statement right after the
//! `reset()`/`end()` must call `key()` of the same argument; the first `key()` of it in each later statement is
//! renamed too, up to the next `reset()`/`end()` statement. A `prev()`, `next()`, `current()` or `pos()` of the
//! argument in a later statement of the block, before it is moved again, keeps the pointer call.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Argument, ExprFunctionCall, IntoNode, Name, Node};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::is_first_class_callable;
use rustor_base::rule::internal::funccall::{self, adopt_leading_trivia};
use rustor_base::rule::internal::keptcomments;
use rustor_base::rule::internal::nodeutil::{identifier_name, node_id, text};
use rustor_base::rule::internal::nodewalk::{
    indentation, inspect, inspect_mut, remove_statements, rewrite_statements, token_text,
};

/// The functions that read or move the internal pointer, which a dropped `reset()`/`end()` would leave elsewhere.
const POINTER_READERS: [&str; 4] = ["prev", "next", "current", "pos"];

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

/// What the rule changes: the positioning statements dropped and the `key()` calls renamed, by address.
#[derive(Default)]
struct Changes {
    removed: HashSet<usize>,
    renamed: HashMap<usize, &'static str>,
}

impl Rule for ArrayKeyFirstLast {
    fn name(&self) -> &'static str {
        "array-key-first-last"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["key"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 3)))
        {
            return false;
        }

        let mut changes = Changes::default();
        rewrite_statements(root, &mut |statements| process(statements, 0, &mut changes));
        if changes.removed.is_empty() {
            return false;
        }

        inspect_mut(root, &mut |node| {
            if let Some(new_name) = changes.renamed.get(&node_id(node))
                && let Node::ExprFunctionCall(call) = node
            {
                unqualify(context.arena, call);
                funccall::rename(context.arena, call, new_name);
            }
            true
        });
        rewrite_statements(root, &mut |statements| {
            for index in 1..statements.len() {
                if changes.removed.contains(&node_id(&statements[index - 1])) {
                    let indent = indentation(&statements[index]);
                    let comments = keptcomments::leading(context.arena, &[&statements[index - 1]], &indent);
                    keptcomments::prepend(context.arena, &mut statements[index], &comments);
                }
            }
            remove_statements(context.arena, statements, &mut |statement| {
                changes.removed.contains(&node_id(statement))
            });
        });
        true
    }
}

/// Drops the leading backslash of `\key()`, as Rector names the call anew.
fn unqualify<'a>(arena: &'a php_parser::ast::Arena, call: &mut ExprFunctionCall<'a>) {
    let Some(Node::NameFullyQualified(qualified)) = &mut call.function else {
        return;
    };
    let mut name = Name {
        parts: qualified.parts.take(),
        separator_tkns: qualified.separator_tkns.take(),
        ..Default::default()
    }
    .node(arena);
    if let Some(qualified) = call.function.take() {
        adopt_leading_trivia(arena, &mut name, &qualified);
    }
    call.function = Some(name);
}

/// Rector's `processArrayKeyFirstLast()`: from jump on, the first `reset()`/`end()` statement whose next statement
/// calls `key()` of the same argument goes, with the `key()` calls that read the position it set.
fn process(statements: &[Node<'_>], jump: usize, changes: &mut Changes) {
    for index in jump..statements.len().saturating_sub(1) {
        let Some((new_name, argument)) = positioning(&statements[index]) else {
            continue;
        };
        let Some(key_call) = key_call(&statements[index + 1], argument, changes) else {
            continue;
        };
        if pointer_read_next(&statements[index + 1..], argument) {
            continue;
        }
        changes.renamed.insert(key_call, new_name);
        rename_next_key_calls(statements, index + 2, argument, new_name, changes);
        changes.removed.insert(node_id(&statements[index]));
        return;
    }
}

/// Rector's `changeNextKeyCall()`: renames the first `key()` of the argument in each following statement, up to
/// the next `reset()`/`end()` statement, which is processed in turn.
fn rename_next_key_calls(
    statements: &[Node<'_>],
    from: usize,
    argument: &Argument<'_>,
    new_name: &'static str,
    changes: &mut Changes,
) {
    for (index, statement) in statements.iter().enumerate().skip(from) {
        if pointer_call(statement, &["reset", "end"]).is_some() {
            process(statements, index, changes);
            break;
        }
        if let Some(key_call) = key_call(statement, argument, changes) {
            changes.renamed.insert(key_call, new_name);
        }
    }
}

/// A `reset(...);` or `end(...);` statement spelled in lowercase, with the function its `key()` becomes and the
/// argument it moves.
fn positioning<'t, 'a>(statement: &'t Node<'a>) -> Option<(&'static str, &'t Argument<'a>)> {
    let call = pointer_call(statement, &["reset", "end"])?;
    let new_name = match text(funccall::single_name_part(call.function.as_ref())?.value) {
        "reset" => "array_key_first",
        "end" => "array_key_last",
        _ => return None,
    };
    Some((new_name, array_argument(call)?))
}

/// The call of the expression statement, when it calls one of the functions, in any casing.
fn pointer_call<'t, 'a>(statement: &'t Node<'a>, names: &[&str]) -> Option<&'t ExprFunctionCall<'a>> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let Some(Node::ExprFunctionCall(call)) = &expression.expr else {
        return None;
    };
    is_call_of(call, names).then_some(call)
}

fn is_call_of(call: &ExprFunctionCall<'_>, names: &[&str]) -> bool {
    funccall::single_name_part(call.function.as_ref())
        .is_some_and(|part| names.iter().any(|name| text(part.value).eq_ignore_ascii_case(name)))
}

/// The first `key()` call in the statement of an argument written as the one given, not yet renamed.
fn key_call(statement: &Node<'_>, argument: &Argument<'_>, changes: &Changes) -> Option<usize> {
    let wanted = token_text_of(argument);
    let mut found = None;
    inspect(statement, &mut |node| {
        if found.is_some() {
            return false;
        }
        if let Node::ExprFunctionCall(call) = node
            && is_call_of(call, &["key"])
            && !changes.renamed.contains_key(&node_id(node))
            && array_argument(call).is_some_and(|key_argument| token_text_of(key_argument) == wanted)
        {
            found = Some(node_id(node));
        }
        found.is_none()
    });
    found
}

/// Rector's `hasInternalPointerUsedNext()`: whether a statement reads or moves the pointer of the argument before
/// one statement moves it again with `reset()`/`end()`.
fn pointer_read_next(statements: &[Node<'_>], argument: &Argument<'_>) -> bool {
    let Some(wanted) = argument.expr.as_ref().map(token_text) else {
        return true;
    };
    let same_value = |call: &ExprFunctionCall<'_>| {
        array_argument(call)
            .and_then(|other| other.expr.as_ref())
            .is_some_and(|other| token_text(other) == wanted)
    };
    for statement in statements {
        if pointer_call(statement, &["reset", "end"]).is_some_and(same_value) {
            return false;
        }
        let mut read = false;
        inspect(statement, &mut |node| {
            if let Node::ExprFunctionCall(call) = node
                && is_call_of(call, &POINTER_READERS)
            {
                read |= is_first_class_callable(call.args.as_deref().unwrap_or_default())
                    || array_argument(call).is_none()
                    || same_value(call);
            }
            !read
        });
        if read {
            return true;
        }
    }
    false
}

/// PHP-Parser's `getArg('array', 0)`: the argument named `array`, else the first one when unnamed; none of a
/// first-class callable, nor a spread one.
fn array_argument<'t, 'a>(call: &'t ExprFunctionCall<'a>) -> Option<&'t Argument<'a>> {
    let arguments = call.args.as_deref().unwrap_or_default();
    if is_first_class_callable(arguments) {
        return None;
    }
    arguments.iter().enumerate().find_map(|(position, argument)| {
        let Node::Argument(argument) = argument else {
            return None;
        };
        if argument.variadic_tkn.is_some() {
            return None;
        }
        let matches = match &argument.name {
            Some(name) => identifier_name(Some(name)) == Some("array"),
            None => position == 0,
        };
        matches.then_some(&**argument)
    })
}

/// How an argument reads, name included, as Rector compares two printed nodes.
fn token_text_of(argument: &Argument<'_>) -> String {
    let name = identifier_name(argument.name.as_ref()).unwrap_or_default();
    format!("{name}:{}", argument.expr.as_ref().map(token_text).unwrap_or_default())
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
    fn keeps_the_comment_of_the_removed_statement() {
        assert_rule(
            &ArrayKeyFirstLast::default(),
            "<?php function last($items) {\n    // move to the last one\n    end($items);\n\n    // read its key\n    $lastKey = key($items);\n}",
            "<?php function last($items) {\n    // move to the last one\n    // read its key\n    $lastKey = array_key_last($items);\n}",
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
    fn replaces_key_next_to_current_of_another_array() {
        assert_rule(
            &ArrayKeyFirstLast::default(),
            "<?php function run(array $pricesByDate, array $labels) {\n    end($pricesByDate);\n    $date = key($pricesByDate);\n    $label = current($labels);\n}",
            "<?php function run(array $pricesByDate, array $labels) {\n    $date = array_key_last($pricesByDate);\n    $label = current($labels);\n}",
        );
    }

    #[test]
    fn leaves_a_pointer_read_by_current_after_end_untouched() {
        let source = "<?php function run(array $pricesByDate) {\n    end($pricesByDate);\n    $date = key($pricesByDate);\n    $price = current($pricesByDate);\n}";
        assert_rule(&ArrayKeyFirstLast::default(), source, source);
    }

    #[test]
    fn leaves_a_pointer_read_by_pos_in_the_same_statement_untouched() {
        let source = "<?php function run(array $pricesByDate) {\n    end($pricesByDate);\n    return [key($pricesByDate), pos($pricesByDate)];\n}";
        assert_rule(&ArrayKeyFirstLast::default(), source, source);
    }

    #[test]
    fn replaces_key_when_the_pointer_is_moved_again_before_current() {
        assert_rule(
            &ArrayKeyFirstLast::default(),
            "<?php function run(array $pricesByDate) {\n    end($pricesByDate);\n    $date = key($pricesByDate);\n    reset($pricesByDate);\n    $firstPrice = current($pricesByDate);\n}",
            "<?php function run(array $pricesByDate) {\n    $date = array_key_last($pricesByDate);\n    reset($pricesByDate);\n    $firstPrice = current($pricesByDate);\n}",
        );
    }

    #[test]
    fn leaves_a_pointer_moved_only_in_a_branch_untouched() {
        let source = "<?php function run(array $pricesByDate, bool $flag) {\n    end($pricesByDate);\n    $date = key($pricesByDate);\n    if ($flag) {\n        reset($pricesByDate);\n    }\n    return [$date, current($pricesByDate)];\n}";
        assert_rule(&ArrayKeyFirstLast::default(), source, source);
    }

    #[test]
    fn leaves_current_after_a_removed_positioning_call_untouched() {
        let source = "<?php function run(array $items) {\n    reset($items);\n    current($items);\n    end($items);\n    $key = key($items);\n    next($items);\n}";
        assert_rule(&ArrayKeyFirstLast::default(), source, source);
    }

    #[test]
    fn replaces_key_in_an_item_write_and_of_an_item() {
        assert_rule(
            &ArrayKeyFirstLast::default(),
            r"<?php
function run(array $items, array $item, string $c, string $line) {
    end($items);
    $items[key($items)] .= $line;
    end($item[$c]);
    $item[$c][key($item[$c])] .= $line;
    return [$items, $item];
}",
            r"<?php
function run(array $items, array $item, string $c, string $line) {
    $items[array_key_last($items)] .= $line;
    $item[$c][array_key_last($item[$c])] .= $line;
    return [$items, $item];
}",
        );
    }

    #[test]
    fn replaces_key_of_a_property_and_of_an_array_passed_on() {
        assert_rule(
            &ArrayKeyFirstLast::default(),
            r"<?php
function run($object, array $items) {
    end($object->items);
    $last = key($object->items);
    reset($items);
    $first = key($items);
    sort($items);
    return [$last, $first];
}",
            r"<?php
function run($object, array $items) {
    $last = array_key_last($object->items);
    $first = array_key_first($items);
    sort($items);
    return [$last, $first];
}",
        );
    }

    #[test]
    fn leaves_a_key_not_in_the_next_statement_untouched() {
        let source = r"<?php
function run(array $items) {
    reset($items);
    echo 1;
    return key($items);
}";
        assert_rule(&ArrayKeyFirstLast::default(), source, source);
    }

    #[test]
    fn renames_the_first_key_of_each_later_statement() {
        assert_rule(
            &ArrayKeyFirstLast::default(),
            r"<?php
function run(array $items) {
    // move to the end
    end($items);
    if ($items) {
        $k = key($items);
        $j = key($items);
    }
    return \key($items);
}",
            r"<?php
function run(array $items) {
    // move to the end
    if ($items) {
        $k = array_key_last($items);
        $j = key($items);
    }
    return array_key_last($items);
}",
        );
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php function first($items) {\n    reset($items);\n    return key($items);\n}";
        assert_rule(&ArrayKeyFirstLast::new(Some(Version::new(7, 2))), source, source);
    }
}
