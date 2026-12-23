//! Rewrites a by-reference item of a `list()` or `[]` destructuring, which PHP 7.3 added, into a
//! `$item =& $array[key]` statement after the destructuring. Trailing items that are all by reference are dropped
//! from the list, and the list goes when nothing else is left.

use php_parser::ast::{Arena, Node, Vec};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::{
    clone, expression_statements, leading_token, rewrite_statements, set_leading_trivia,
};
use rustor_base::rule::internal::snippet::{parse_expression, print};

/// Downgrades by-reference list assignments.
#[derive(Default)]
pub struct DowngradeListReferenceAssignment;

impl Rule for DowngradeListReferenceAssignment {
    fn name(&self) -> &'static str {
        "downgrade-list-reference-assignment"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["&"]
    }

    /// A destructuring with an item other than a plain variable or nested list, or a key other than a literal, is
    /// left alone.
    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        rewrite_statements(root, &mut |statements| {
            if !statements.iter().any(rewritable) {
                return;
            }
            changed = true;
            let original = std::mem::replace(statements, Vec::new_in(arena));
            for mut statement in original {
                match rewrite(arena, &mut statement) {
                    Some(replacement) => statements.extend(replacement),
                    None => statements.push(statement),
                }
            }
        });
        changed
    }
}

/// The list items and source variable of a destructuring statement this rule rewrites.
fn destructuring<'t, 'a>(statement: &'t Node<'a>) -> Option<(&'t [Node<'a>], &'t Node<'a>)> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let Some(Node::ExprAssign(assign)) = expression.expr.as_ref() else {
        return None;
    };
    let Some(Node::ExprList(list)) = assign.var.as_ref() else {
        return None;
    };
    let items = list.items.as_deref().unwrap_or_default();
    if !supported(items) || !any_by_reference(items) {
        return None;
    }
    let source = assign.expr.as_ref()?;
    let Node::ExprVariable(variable) = source else {
        return None;
    };
    if !matches!(variable.name, Some(Node::Identifier(_))) {
        return None;
    }
    Some((items, source))
}

fn rewritable(statement: &Node<'_>) -> bool {
    destructuring(statement).is_some()
}

fn rewrite<'a>(arena: &'a Arena, statement: &mut Node<'a>) -> Option<std::vec::Vec<Node<'a>>> {
    let (items, source) = destructuring(statement)?;
    let path = print(source);
    let count = items.len();
    let removable = trailing_by_reference(items);
    let Node::StmtExpression(expression) = &mut *statement else {
        return None;
    };
    let Some(Node::ExprAssign(assign)) = expression.expr.as_mut() else {
        return None;
    };
    let Some(Node::ExprList(list)) = assign.var.as_mut() else {
        return None;
    };
    let mut expressions = std::vec::Vec::new();
    if !collect_references(
        arena,
        list.items.as_deref_mut().unwrap_or_default(),
        &path,
        &mut expressions,
    ) {
        return None;
    }
    if removable < count {
        drop_trailing(list.items.as_mut(), list.separator_tkns.as_mut(), removable);
        let kept = expression.expr.as_ref().map(|assign| clone(arena, assign))?;
        expressions.insert(0, kept);
    }
    Some(expression_statements(arena, expressions, statement))
}

/// Whether every item is empty, a plain variable or a nested list of the same, under a literal key or none.
fn supported(items: &[Node<'_>]) -> bool {
    for item in items {
        let Node::ExprArrayItem(item) = item else {
            return false;
        };
        if item.ellipsis_tkn.is_some() {
            return false;
        }
        let Some(value) = item.val.as_ref() else {
            continue;
        };
        if let Some(key) = item.key.as_ref()
            && key_text(key).is_none()
        {
            return false;
        }
        if let Some(nested) = nested_items(value) {
            if item.ampersand_tkn.is_some() || !supported(nested) {
                return false;
            }
            continue;
        }
        let Node::ExprVariable(variable) = value else {
            return false;
        };
        if !matches!(variable.name, Some(Node::Identifier(_))) {
            return false;
        }
    }
    true
}

fn any_by_reference(items: &[Node<'_>]) -> bool {
    items.iter().any(|item| {
        let Node::ExprArrayItem(item) = item else {
            return false;
        };
        item.ampersand_tkn.is_some() || item.val.as_ref().and_then(nested_items).is_some_and(any_by_reference)
    })
}

fn all_by_reference(items: &[Node<'_>]) -> bool {
    items.iter().all(|item| {
        let Node::ExprArrayItem(item) = item else {
            return true;
        };
        let Some(value) = item.val.as_ref() else {
            return true;
        };
        item.ampersand_tkn.is_some() || nested_items(value).is_some_and(all_by_reference)
    })
}

/// Counts the items at the end of the list that are empty, by reference, or nested lists all by reference.
fn trailing_by_reference(items: &[Node<'_>]) -> usize {
    items
        .iter()
        .rev()
        .take_while(|item| {
            let Node::ExprArrayItem(item) = item else {
                return false;
            };
            match item.val.as_ref() {
                None => true,
                Some(value) => item.ampersand_tkn.is_some() || nested_items(value).is_some_and(all_by_reference),
            }
        })
        .count()
}

/// Builds the `$item =& $array[key]` assignments of the by-reference items, dropping their `&` from the list.
fn collect_references<'a>(
    arena: &'a Arena,
    items: &mut [Node<'a>],
    path: &str,
    expressions: &mut std::vec::Vec<Node<'a>>,
) -> bool {
    for (position, item) in items.iter_mut().enumerate() {
        let Node::ExprArrayItem(item) = item else {
            continue;
        };
        let Some(value) = item.val.as_mut() else {
            continue;
        };
        let key = match item.key.as_ref() {
            Some(key) => key_text(key).unwrap_or_default(),
            None => position.to_string(),
        };
        if let Some(nested) = nested_items_mut(value) {
            if !collect_references(arena, nested, &format!("{path}[{key}]"), expressions) {
                return false;
            }
            continue;
        }
        let Some(ampersand) = item.ampersand_tkn else {
            continue;
        };
        let Some(assignment) = parse_expression(arena, &format!("{} =& {path}[{key}]", print(value))) else {
            return false;
        };
        if let Some(leading) = leading_token(value) {
            let trivia: std::vec::Vec<_> = ampersand
                .free_floating
                .unwrap_or_default()
                .iter()
                .chain(leading.free_floating.unwrap_or_default())
                .copied()
                .collect();
            let trivia = if trivia.is_empty() {
                None
            } else {
                Some(&*arena.alloc_slice_copy(&trivia))
            };
            set_leading_trivia(arena, value, trivia);
        }
        item.ampersand_tkn = None;
        expressions.push(assignment);
    }
    true
}

/// Removes the last count items with their separators.
fn drop_trailing<'a>(
    items: Option<&mut Vec<'a, Node<'a>>>,
    separators: Option<&mut Vec<'a, &'a php_parser::token::Token<'a>>>,
    count: usize,
) {
    let Some(items) = items else {
        return;
    };
    let kept = items.len() - count;
    items.truncate(kept);
    if let Some(separators) = separators
        && separators.len() > kept.saturating_sub(1)
    {
        separators.truncate(kept.saturating_sub(1));
    }
}

/// The items of a nested `list()` or `[]` destructuring.
fn nested_items<'t, 'a>(node: &'t Node<'a>) -> Option<&'t [Node<'a>]> {
    match node {
        Node::ExprList(nested) => Some(nested.items.as_deref().unwrap_or_default()),
        Node::ExprArray(nested) => Some(nested.items.as_deref().unwrap_or_default()),
        _ => None,
    }
}

fn nested_items_mut<'t, 'a>(node: &'t mut Node<'a>) -> Option<&'t mut [Node<'a>]> {
    match node {
        Node::ExprList(nested) => Some(nested.items.as_deref_mut().unwrap_or_default()),
        Node::ExprArray(nested) => Some(nested.items.as_deref_mut().unwrap_or_default()),
        _ => None,
    }
}

/// The source of an int or string literal key.
fn key_text(key: &Node<'_>) -> Option<String> {
    match key {
        Node::ScalarString(_) | Node::ScalarLnumber(_) => Some(print(key)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeListReferenceAssignment;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradeListReferenceAssignment, Version::new(8, 4), source, expected);
    }

    #[test]
    fn replaces_a_list_of_references() {
        check(
            "<?php
function run($array)
{
    list(&$a, &$b) = $array;
}",
            "<?php
function run($array)
{
    $a =& $array[0];
    $b =& $array[1];
}",
        );
    }

    #[test]
    fn drops_trailing_references_from_the_list() {
        check(
            "<?php
function run($array)
{
    [$a, &$b] = $array;
}",
            "<?php
function run($array)
{
    [$a] = $array;
    $b =& $array[1];
}",
        );
    }

    #[test]
    fn keeps_a_reference_in_the_middle_by_value() {
        check(
            "<?php
function run($array)
{
    list('a' => $a, 'b' => &$b, 'c' => $c) = $array;
}",
            "<?php
function run($array)
{
    list('a' => $a, 'b' => $b, 'c' => $c) = $array;
    $b =& $array['b'];
}",
        );
    }

    #[test]
    fn follows_nested_lists() {
        check(
            "<?php
function run($array)
{
    list(&$a, $b, list(&$c, $d)) = $array;
}",
            "<?php
function run($array)
{
    list($a, $b, list($c, $d)) = $array;
    $a =& $array[0];
    $c =& $array[2][0];
}",
        );
    }

    #[test]
    fn counts_skipped_items() {
        check(
            "<?php
function run($array)
{
    list(&$a, $b,, $d, &$e) = $array;
}",
            "<?php
function run($array)
{
    list($a, $b,, $d) = $array;
    $a =& $array[0];
    $e =& $array[4];
}",
        );
    }

    #[test]
    fn leaves_a_list_without_references_alone() {
        let source = "<?php
list($a, $b) = $array;";
        check(source, source);
    }

    #[test]
    fn leaves_a_computed_key_alone() {
        let source = "<?php
[self::KEY => &$a] = $array;";
        check(source, source);
    }

    #[test]
    fn leaves_a_call_on_the_right_alone() {
        let source = "<?php
[&$a] = $this->items();";
        check(source, source);
    }
}
