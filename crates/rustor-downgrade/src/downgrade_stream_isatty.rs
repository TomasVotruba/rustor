//! Replaces `stream_isatty()`, which PHP 7.2 added, with a call to a polyfill closure defined right before the
//! statement, as Rector does.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Arena, Node, Vec};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::{
    counted_name, function_exists_guarded, is_function_like, node_id, place_before, scopes, top_expressions,
    variable_names,
};
use rustor_base::rule::internal::funccall::single_name_part;
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{indentation, inspect, inspect_mut, rewrite_statements};
use rustor_base::rule::internal::snippet::{parse_expression, parse_statements, replacement};

/// Rector's isatty closure, as its printer writes it.
const POLYFILL: &[&str] = &[
    r"function ($stream) {",
    r"    if (\function_exists('stream_isatty')) {",
    r"        return stream_isatty($stream);",
    r"    }",
    r"    if (!\is_resource($stream)) {",
    r"        trigger_error('stream_isatty() expects parameter 1 to be resource, ' . \gettype($stream) . ' given', \E_USER_WARNING);",
    r"        return false;",
    r"    }",
    r"    if ('\\' === \DIRECTORY_SEPARATOR) {",
    r"        $stat = @fstat($stream);",
    r"        // Check if formatted mode is S_IFCHR",
    r"        return $stat ? 020000 === ($stat['mode'] & 0170000) : false;",
    r"    }",
    r"    return \function_exists('posix_isatty') && @posix_isatty($stream);",
    r"};",
];

/// The variables the polyfill closure itself uses.
const POLYFILL_VARIABLES: &[&str] = &["$stream", "$stat"];

/// Downgrades `stream_isatty()` calls, leaving a call guarded by `function_exists('stream_isatty')` alone.
pub struct DowngradeStreamIsatty;

/// The variable names of each scope, read the first time a scope needs them, as the tree is then.
struct ScopeNames {
    /// The enclosing scope of each scope, by node id.
    parents: HashMap<usize, Option<usize>>,
    /// The names each scope had before any change.
    initial: HashMap<usize, HashSet<String>>,
    /// The names polyfills inserted inside a scope added before it was read.
    inserted: HashMap<usize, HashSet<String>>,
    /// The names of the scopes read so far.
    read: HashMap<usize, HashSet<String>>,
}

impl ScopeNames {
    fn collect(root: &Node<'_>) -> Self {
        let mut names = ScopeNames {
            parents: HashMap::new(),
            initial: HashMap::new(),
            inserted: HashMap::new(),
            read: HashMap::new(),
        };
        names.collect_scope(root, None);
        names
    }

    fn collect_scope(&mut self, scope: &Node<'_>, parent: Option<usize>) {
        let id = node_id(scope);
        self.parents.insert(id, parent);
        self.initial.insert(id, variable_names(scope));
        inspect(scope, &mut |node| {
            if !std::ptr::eq(node, scope) && opens_scope(node) {
                self.collect_scope(node, Some(id));
                return false;
            }
            true
        });
    }

    /// Takes the next free polyfill variable of a scope.
    fn take(&mut self, scope: usize) -> String {
        let names = self.read.entry(scope).or_insert_with(|| {
            let mut names = self.initial.get(&scope).cloned().unwrap_or_default();
            names.extend(self.inserted.get(&scope).into_iter().flatten().cloned());
            names
        });
        let variable = counted_name("streamIsatty", names);
        names.insert(variable.clone());
        variable
    }

    /// Records a polyfill defined in a scope, which every enclosing scope not read yet will see.
    fn defined(&mut self, scope: usize, variable: &str) {
        let mut current = Some(scope);
        while let Some(id) = current {
            if !self.read.contains_key(&id) {
                let inserted = self.inserted.entry(id).or_default();
                inserted.insert(variable.to_string());
                inserted.extend(POLYFILL_VARIABLES.iter().map(|name| name.to_string()));
            }
            current = self.parents.get(&id).copied().flatten();
        }
    }
}

fn opens_scope(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::StmtFunction(_) | Node::StmtClassMethod(_) | Node::ExprClosure(_)
    )
}

impl Rule for DowngradeStreamIsatty {
    fn name(&self) -> &'static str {
        "downgrade-stream-isatty"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["stream_isatty"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let guarded = function_exists_guarded(root, "stream_isatty");
        let statement_scopes: HashMap<usize, usize> = scopes(root)
            .into_iter()
            .map(|(id, scope)| (id, node_id(scope)))
            .collect();
        let mut names = ScopeNames::collect(root);
        let mut changed = false;
        rewrite_statements(root, &mut |statements| {
            let original = std::mem::replace(statements, Vec::new_in(arena));
            for mut statement in original {
                let calls = isatty_calls(&statement, &guarded);
                let scope = statement_scopes.get(&node_id(&statement)).copied();
                if let (false, Some(scope)) = (calls.is_empty(), scope)
                    && let Some(closure) = polyfill(arena, &mut statement, &calls, scope, &mut names)
                {
                    statements.extend(closure);
                    changed = true;
                }
                statements.push(statement);
            }
        });
        changed
    }
}

/// Defines the polyfill for a statement and points its calls at it, returning the definition.
fn polyfill<'a>(
    arena: &'a Arena,
    statement: &mut Node<'a>,
    calls: &HashSet<usize>,
    scope: usize,
    names: &mut ScopeNames,
) -> Option<Vec<'a, Node<'a>>> {
    let indent = indentation(statement);
    let variable = names.take(scope);
    let mut closure = parse_statements(
        arena,
        &format!("{variable} = {}", POLYFILL.join(&format!("\n{indent}"))),
    )?;
    if !place_before(arena, statement, &mut closure, &indent) {
        return None;
    }
    names.defined(scope, &variable);
    inspect_mut(statement, &mut |node| {
        if calls.contains(&node_id(node))
            && let Node::ExprFunctionCall(call) = node
            && let Some(function) = &call.function
            && let Some(parsed) = parse_expression(arena, &variable)
        {
            call.function = Some(replacement(arena, parsed, function));
        }
        true
    });
    Some(closure)
}

/// The unguarded `stream_isatty()` calls a statement evaluates itself, outside a nested function.
fn isatty_calls(statement: &Node<'_>, guarded: &HashSet<usize>) -> HashSet<usize> {
    let mut calls = HashSet::new();
    for expression in top_expressions(statement) {
        inspect(expression, &mut |node| {
            // like Rector, a call in an arrow function, which sees the variables of the statement's scope
            if is_function_like(node) && !matches!(node, Node::ExprArrowFunction(_)) {
                return false;
            }
            let Node::ExprFunctionCall(call) = node else {
                return true;
            };
            if guarded.contains(&node_id(node)) {
                return true;
            }
            if single_name_part(call.function.as_ref())
                .is_some_and(|part| text(part.value).eq_ignore_ascii_case("stream_isatty"))
            {
                calls.insert(node_id(node));
            }
            true
        });
    }
    calls
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeStreamIsatty;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradeStreamIsatty, Version::new(8, 4), source, expected);
    }

    #[test]
    fn defines_the_polyfill_before_the_statement() {
        check(
            r"<?php
function run($stream)
{
    $isStream = stream_isatty($stream);
}",
            r"<?php
function run($stream)
{
    $streamIsatty = function ($stream) {
        if (\function_exists('stream_isatty')) {
            return stream_isatty($stream);
        }
        if (!\is_resource($stream)) {
            trigger_error('stream_isatty() expects parameter 1 to be resource, ' . \gettype($stream) . ' given', \E_USER_WARNING);
            return false;
        }
        if ('\\' === \DIRECTORY_SEPARATOR) {
            $stat = @fstat($stream);
            // Check if formatted mode is S_IFCHR
            return $stat ? 020000 === ($stat['mode'] & 0170000) : false;
        }
        return \function_exists('posix_isatty') && @posix_isatty($stream);
    };
    $isStream = $streamIsatty($stream);
}",
        );
    }

    #[test]
    fn numbers_the_variable_when_the_name_is_taken() {
        check(
            r"<?php
function run($stream)
{
    $streamIsatty = 1;
    return stream_isatty($stream);
}",
            r"<?php
function run($stream)
{
    $streamIsatty = 1;
    $streamIsatty2 = function ($stream) {
        if (\function_exists('stream_isatty')) {
            return stream_isatty($stream);
        }
        if (!\is_resource($stream)) {
            trigger_error('stream_isatty() expects parameter 1 to be resource, ' . \gettype($stream) . ' given', \E_USER_WARNING);
            return false;
        }
        if ('\\' === \DIRECTORY_SEPARATOR) {
            $stat = @fstat($stream);
            // Check if formatted mode is S_IFCHR
            return $stat ? 020000 === ($stat['mode'] & 0170000) : false;
        }
        return \function_exists('posix_isatty') && @posix_isatty($stream);
    };
    return $streamIsatty2($stream);
}",
        );
    }

    #[test]
    fn leaves_a_call_guarded_by_function_exists_alone() {
        check(
            r"<?php
function run($stream)
{
    if (function_exists('stream_isatty')) {
        return stream_isatty($stream);
    }
    return null;
}",
            r"<?php
function run($stream)
{
    if (function_exists('stream_isatty')) {
        return stream_isatty($stream);
    }
    return null;
}",
        );
    }
}
