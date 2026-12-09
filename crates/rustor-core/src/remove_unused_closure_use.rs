//! Drops a variable a closure imports with `use` but never reads. A
//! by-reference import is kept, as is every import of a closure whose body may
//! reach a variable by a computed name.

use php_parser::ast::{Arena, ExprClosure, Node};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::{nodeutil, nodewalk, variablescope};

/// Removes closure `use` imports the closure body never reads.
pub struct RemoveUnusedClosureUse;

impl Rule for RemoveUnusedClosureUse {
    fn name(&self) -> &'static str {
        "remove-unused-closure-use"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            if let Node::ExprClosure(closure) = node {
                changed |= remove_unused(arena, closure);
            }
            true
        });
        changed
    }
}

/// Returns whether it removed any import.
fn remove_unused<'a>(arena: &'a Arena, closure: &mut ExprClosure<'a>) -> bool {
    let uses_count = closure.uses.as_ref().map_or(0, |uses| uses.len());
    if uses_count == 0 {
        return false;
    }
    let body = closure.stmts.as_deref().unwrap_or_default();
    if body.iter().any(variablescope::has_hidden_access) {
        return false;
    }

    let unused: std::vec::Vec<usize> = closure
        .uses
        .as_deref()
        .unwrap_or_default()
        .iter()
        .enumerate()
        .filter_map(|(index, item)| {
            let Node::ExprClosureUse(item) = item else {
                return None;
            };
            if item.ampersand_tkn.is_some() {
                return None;
            }
            let Some(Node::ExprVariable(variable)) = item.var.as_ref() else {
                return None;
            };
            let name = nodeutil::identifier_name(variable.name.as_ref())?;
            let count: usize = body
                .iter()
                .map(|statement| variablescope::count_variable(statement, name))
                .sum();
            (count == 0).then_some(index)
        })
        .collect();

    // walk backwards so removing an import keeps the earlier indexes valid
    for &index in unused.iter().rev() {
        remove_use(arena, closure, index);
    }

    if closure.uses.as_ref().is_some_and(|uses| uses.is_empty()) {
        closure.uses = None;
        closure.use_separator_tkns = None;
        closure.use_tkn = None;
        closure.use_open_parenthesis_tkn = None;
        closure.use_close_parenthesis_tkn = None;
    }
    !unused.is_empty()
}

/// Drops one import with the comma that belongs to it: the one after it, or
/// the one before it for the last import, so a trailing comma survives.
fn remove_use<'a>(arena: &'a Arena, closure: &mut ExprClosure<'a>, index: usize) {
    let Some(uses) = closure.uses.as_mut() else {
        return;
    };
    let is_last = index + 1 == uses.len();
    if !is_last
        && nodewalk::leading_token(&uses[index + 1]).is_some()
        && let Some(own) = nodewalk::leading_token(&uses[index])
    {
        nodewalk::set_leading_trivia(arena, &mut uses[index + 1], own.free_floating);
    }
    uses.remove(index);

    let separator_index = if is_last { index.checked_sub(1) } else { Some(index) };
    if let Some(separator_index) = separator_index
        && let Some(separators) = closure.use_separator_tkns.as_mut()
        && separator_index < separators.len()
    {
        separators.remove(separator_index);
    }
}

#[cfg(test)]
mod tests {
    use super::RemoveUnusedClosureUse;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveUnusedClosureUse, source, expected);
    }

    #[test]
    fn drops_the_only_unused_import_with_its_use_clause() {
        check(
            r#"<?php
$callback = function () use ($value) {
    return 'value';
};"#,
            r#"<?php
$callback = function () {
    return 'value';
};"#,
        );
    }

    #[test]
    fn drops_the_first_unused_import_of_several() {
        check(
            r#"<?php
$callback = function () use ($first, $second) {
    return $second;
};"#,
            r#"<?php
$callback = function () use ($second) {
    return $second;
};"#,
        );
    }

    #[test]
    fn drops_the_last_unused_import_of_several() {
        check(
            r#"<?php
$callback = function () use ($first, $second) {
    return $first;
};"#,
            r#"<?php
$callback = function () use ($first) {
    return $first;
};"#,
        );
    }

    #[test]
    fn keeps_a_trailing_comma() {
        check(
            r#"<?php
$callback = function () use ($first, $second,) {
    return $first;
};"#,
            r#"<?php
$callback = function () use ($first,) {
    return $first;
};"#,
        );
    }

    #[test]
    fn keeps_a_return_type() {
        check(
            r#"<?php
$callback = function () use ($value): string {
    return 'value';
};"#,
            r#"<?php
$callback = function (): string {
    return 'value';
};"#,
        );
    }

    #[test]
    fn keeps_an_import_read_in_string_interpolation() {
        check(
            r#"<?php
$callback = function () use ($value) {
    return "value $value";
};"#,
            r#"<?php
$callback = function () use ($value) {
    return "value $value";
};"#,
        );
    }

    #[test]
    fn keeps_an_import_read_in_dollar_curly_interpolation() {
        check(
            r#"<?php
$callback = function () use ($value) {
    return "value ${value}";
};"#,
            r#"<?php
$callback = function () use ($value) {
    return "value ${value}";
};"#,
        );
    }

    #[test]
    fn keeps_an_import_read_by_a_nested_arrow_function() {
        check(
            r#"<?php
$callback = function () use ($value) {
    return fn () => $value;
};"#,
            r#"<?php
$callback = function () use ($value) {
    return fn () => $value;
};"#,
        );
    }

    #[test]
    fn keeps_a_by_reference_import() {
        check(
            r#"<?php
$callback = function () use (&$value) {
    return 1;
};"#,
            r#"<?php
$callback = function () use (&$value) {
    return 1;
};"#,
        );
    }

    #[test]
    fn keeps_imports_when_compact_reads_variables_by_name() {
        check(
            r#"<?php
$callback = function () use ($value) {
    return compact('value');
};"#,
            r#"<?php
$callback = function () use ($value) {
    return compact('value');
};"#,
        );
    }

    #[test]
    fn keeps_imports_when_a_variable_variable_may_read_them() {
        check(
            r#"<?php
$callback = function ($name) use ($value) {
    return $$name;
};"#,
            r#"<?php
$callback = function ($name) use ($value) {
    return $$name;
};"#,
        );
    }
}
