//! Drops a redundant strict comparison of a bool against a true/false literal:
//! `in_array($x, $items) === true` becomes `in_array($x, $items)`,
//! `... !== false` keeps the expression and `... !== true` negates it. It fires
//! only when the compared expression is a bool from its syntax alone, or a
//! variable the flow pass proves holds a bool. A comparison assigned back to the
//! very variable it would reduce to is left alone.

use std::collections::{HashMap, HashSet};

use php_parser::ast::Node;
use php_parser::token::{Token, TokenId};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::boolexpr::{is_bool, is_false, is_true, negate};
use rustor_base::rule::internal::flow::Kind;
use rustor_base::rule::internal::nativefunction;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{comment_text, inspect, leading_token, replace, set_leading_trivia};

/// Simplifies a strict comparison of a bool expression to true or false.
pub struct SimplifyBoolIdenticalTrue;

fn address(node: &Node<'_>) -> usize {
    match node {
        Node::ExprBinaryIdentical(comparison) => std::ptr::from_ref(&**comparison) as *const () as usize,
        Node::ExprBinaryNotIdentical(comparison) => std::ptr::from_ref(&**comparison) as *const () as usize,
        _ => 0,
    }
}

/// The parts of a strict comparison to a bool literal.
struct Comparison<'t, 'a> {
    kept: &'t Node<'a>,
    literal: &'t Node<'a>,
    yoda: bool,
    identical: bool,
    operator: Option<&'a Token<'a>>,
}

fn comparison<'t, 'a>(node: &'t Node<'a>) -> Option<Comparison<'t, 'a>> {
    let (left, right, operator, identical) = match node {
        Node::ExprBinaryIdentical(comparison) => (&comparison.left, &comparison.right, comparison.op_tkn, true),
        Node::ExprBinaryNotIdentical(comparison) => (&comparison.left, &comparison.right, comparison.op_tkn, false),
        _ => return None,
    };
    let (left, right) = (left.as_ref()?, right.as_ref()?);
    let (kept, literal, yoda) = if is_bool_literal(right) {
        (left, right, false)
    } else {
        (right, left, true)
    };
    Some(Comparison {
        kept,
        literal,
        yoda,
        identical,
        operator,
    })
}

impl Rule for SimplifyBoolIdenticalTrue {
    fn name(&self) -> &'static str {
        "simplify-bool-identical-true"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["===", "!=="]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut simplified = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let mut resolver = None;
            let mut is_bool_expression = |expr: &Node<'_>| {
                // PHPStan types `@rename()` as `rename()`
                let quiet = match expr {
                    Node::ExprErrorSuppress(suppress) => suppress.expr.as_ref().unwrap_or(expr),
                    _ => expr,
                };
                if is_bool(expr) || nativefunction::is_bool_call(quiet) {
                    return true;
                }
                if !matches!(expr, Node::ExprVariable(_)) {
                    return false;
                }
                // the resolver walks the whole file, so build it only once a variable needs it
                resolver
                    .get_or_insert_with(|| context.file_object_types(tree))
                    .kind(expr)
                    == Kind::Bool
            };
            // the variable each assignment writes, keyed by its assigned comparison
            let mut assigned_to: HashMap<usize, &str> = HashMap::new();
            inspect(tree, &mut |node| {
                if let Node::ExprAssign(assign) = node
                    && let Some(expr) = assign.expr.as_ref()
                    && let Some(Node::ExprVariable(variable)) = assign.var.as_ref()
                    && let Some(name) = identifier_name(variable.name.as_ref())
                {
                    assigned_to.insert(address(expr), name);
                }
                true
            });
            inspect(tree, &mut |node| {
                let Some(parts) = comparison(node) else {
                    return true;
                };
                if !is_bool_literal(parts.literal) || is_bool_literal(parts.kept) || !is_bool_expression(parts.kept) {
                    return true;
                }
                // a comment on a dropped token would be lost; a yoda literal's
                // leading comment moves onto the kept expression
                if has_comment(parts.operator) || (!parts.yoda && !comment_text(parts.literal).is_empty()) {
                    return true;
                }
                if leading_token(node).is_none() {
                    return true;
                }
                let keeps =
                    (parts.identical && is_true(parts.literal)) || (!parts.identical && is_false(parts.literal));
                if !keeps && parts.identical && !matches!(parts.kept, Node::ExprBooleanNot(_)) {
                    // `!$x === false` is `$x`; any other `=== false` would only gain a `!`
                    return true;
                }
                // the rewrite would leave a dead `$value = $value`
                if keeps
                    && let Node::ExprVariable(variable) = parts.kept
                    && let Some(name) = identifier_name(variable.name.as_ref())
                    && assigned_to.get(&address(node)) == Some(&name)
                {
                    return true;
                }
                simplified.insert(address(node));
                true
            });
        }
        if simplified.is_empty() {
            return false;
        }
        let arena = context.arena;
        replace(root, &mut |node| {
            if !simplified.contains(&address(node)) {
                return None;
            }
            let leading_trivia = leading_token(node).and_then(|token| token.free_floating);
            let (identical, literal_is_true) = {
                let parts = comparison(node)?;
                (parts.identical, is_true(parts.literal))
            };
            let (left, right) = match node {
                Node::ExprBinaryIdentical(comparison) => (&mut comparison.left, &mut comparison.right),
                Node::ExprBinaryNotIdentical(comparison) => (&mut comparison.left, &mut comparison.right),
                _ => return None,
            };
            let kept = if right.as_ref().is_some_and(is_bool_literal) {
                left.take()?
            } else {
                right.take()?
            };
            let keeps = identical == literal_is_true;
            let mut result = if keeps { kept } else { negate(arena, kept) };
            if leading_token(&result).is_some() {
                set_leading_trivia(arena, &mut result, leading_trivia);
            }
            Some(result)
        });
        true
    }
}

fn is_bool_literal(expr: &Node<'_>) -> bool {
    is_true(expr) || is_false(expr)
}

fn has_comment(carrier: Option<&Token<'_>>) -> bool {
    carrier.and_then(|carrier| carrier.free_floating).is_some_and(|trivia| {
        trivia
            .iter()
            .any(|item| item.id == TokenId::T_COMMENT || item.id == TokenId::T_DOC_COMMENT)
    })
}

#[cfg(test)]
mod tests {
    use super::SimplifyBoolIdenticalTrue;
    use rustor_base::testing::assert_rule;

    #[test]
    fn applies() {
        let cases = [
            // drops === true after a bool function call
            (
                "<?php
$match = in_array($value, $items, true) === true;",
                "<?php
$match = in_array($value, $items, true);",
            ),
            // drops === true after a native bool function call, error suppressed
            (
                "<?php
$moved = @rename($from, $to) === true;",
                "<?php
$moved = @rename($from, $to);",
            ),
            // keeps a call that may return false or a string
            (
                "<?php
$read = file_get_contents($path) !== false;",
                "<?php
$read = file_get_contents($path) !== false;",
            ),
            // drops !== false after a bool function call
            (
                "<?php
$match = in_array($value, $items, TRUE) !== FALSE;",
                "<?php
$match = in_array($value, $items, TRUE);",
            ),
            // negates !== true
            (
                "<?php
$match = is_string($value) !== true;",
                "<?php
$match = !is_string($value);",
            ),
            // inverts a bracketed comparison
            (
                "<?php
$match = ($a === $b) !== true;",
                "<?php
$match = ($a !== $b);",
            ),
            // negates a bracketed logical expression
            (
                "<?php
$match = ($a && $b) !== true;",
                "<?php
$match = !($a && $b);",
            ),
            // drops the negation of !$x === false
            (
                "<?php
$match = !is_string($value) === false;",
                "<?php
$match = is_string($value);",
            ),
            // casts a non-bool operand of !$x === false
            (
                "<?php
$match = !$value === false;",
                "<?php
$match = (bool) $value;",
            ),
            // handles a yoda comparison
            (
                "<?php
if (true === $value instanceof Foo) {
}",
                "<?php
if ($value instanceof Foo) {
}",
            ),
            // keeps the leading trivia of a yoda comparison
            (
                "<?php
return
    true === isset($a);",
                "<?php
return
    isset($a);",
            ),
            // keeps a non-bool variable compared to true
            (
                "<?php
$match = $value === true;",
                "<?php
$match = $value === true;",
            ),
            // drops !== false after a local assigned a bool function call
            (
                "<?php
function run($value, $items) {
    $match = in_array($value, $items, true);
    $result = false !== $match;
}",
                "<?php
function run($value, $items) {
    $match = in_array($value, $items, true);
    $result = $match;
}",
            ),
            // keeps a comparison that would reduce to a self-assignment
            (
                "<?php
function run($value, $items) {
    $match = in_array($value, $items, true);
    $match = false !== $match;
    $match = $match === true;
}",
                "<?php
function run($value, $items) {
    $match = in_array($value, $items, true);
    $match = false !== $match;
    $match = $match === true;
}",
            ),
            // negates a comparison assigned back to its own variable
            (
                "<?php
function run($value, $items) {
    $match = in_array($value, $items, true);
    $match = $match !== true;
}",
                "<?php
function run($value, $items) {
    $match = in_array($value, $items, true);
    $match = !$match;
}",
            ),
            // keeps a local read before its bool assignment
            (
                "<?php
function run($value, $items) {
    $result = $match === true;
    $match = in_array($value, $items, true);
}",
                "<?php
function run($value, $items) {
    $result = $match === true;
    $match = in_array($value, $items, true);
}",
            ),
            // a local assigned only conditionally is a bool where it is defined, as PHPStan reads it
            (
                "<?php
function run($value, $items) {
    if ($value) {
        $match = in_array($value, $items, true);
    }
    return $match === true;
}",
                "<?php
function run($value, $items) {
    if ($value) {
        $match = in_array($value, $items, true);
    }
    return $match;
}",
            ),
            // keeps a local later reassigned a non-bool
            (
                "<?php
function run($value, $items) {
    $match = in_array($value, $items, true);
    $match = $value;
    return $match === true;
}",
                "<?php
function run($value, $items) {
    $match = in_array($value, $items, true);
    $match = $value;
    return $match === true;
}",
            ),
            // keeps a local passed by reference
            (
                "<?php
function run($value, $items) {
    $match = in_array($value, $items, true);
    preg_match('/a/', $value, $match);
    return $match === true;
}",
                "<?php
function run($value, $items) {
    $match = in_array($value, $items, true);
    preg_match('/a/', $value, $match);
    return $match === true;
}",
            ),
            // keeps a method call compared to true
            (
                "<?php
$match = $this->isValid() === true;",
                "<?php
$match = $this->isValid() === true;",
            ),
            // keeps a bool expression compared to false
            (
                "<?php
$match = is_string($value) === false;",
                "<?php
$match = is_string($value) === false;",
            ),
            // keeps a loose comparison
            (
                "<?php
$match = is_string($value) == true;",
                "<?php
$match = is_string($value) == true;",
            ),
            // keeps a first-class callable
            (
                "<?php
$match = in_array(...) === true;",
                "<?php
$match = in_array(...) === true;",
            ),
            // keeps a comparison whose literal carries a comment
            (
                "<?php
$match = is_string($value) === /* strict */ true;",
                "<?php
$match = is_string($value) === /* strict */ true;",
            ),
        ];
        for (source, expected) in cases {
            assert_rule(&SimplifyBoolIdenticalTrue, source, expected);
        }
    }
}
