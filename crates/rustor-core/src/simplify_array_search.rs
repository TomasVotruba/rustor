//! Turns `array_search($needle, $haystack) !== false` into
//! `in_array($needle, $haystack)`, and the `=== false` form into its negation.
//! Both functions compare the same way, so the arguments carry over unchanged.

use php_parser::ast::{Arena, ExprBooleanNot, IntoNode, Node};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall::{adopt_leading_trivia, is_constant, named};
use rustor_base::rule::internal::nodewalk::{leading_token, replace, set_leading_trivia};
use rustor_base::rule::internal::tokens;

/// Replaces an `array_search()` compared against false with `in_array()`.
pub struct SimplifyArraySearch;

impl Rule for SimplifyArraySearch {
    fn name(&self) -> &'static str {
        "simplify-array-search"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        replace(root, &mut |node| {
            let replacement = rewrite(arena, node);
            changed |= replacement.is_some();
            replacement
        });
        changed
    }
}

/// The replacement of an `array_search()` compared against false.
fn rewrite<'a>(arena: &'a Arena, node: &mut Node<'a>) -> Option<Node<'a>> {
    let (left, right, negate) = match node {
        Node::ExprBinaryNotIdentical(comparison) => (&mut comparison.left, &mut comparison.right, false),
        Node::ExprBinaryIdentical(comparison) => (&mut comparison.left, &mut comparison.right, true),
        _ => return None,
    };
    let mut call = compared_call(arena, left, right)?;
    rename(arena, &mut call);
    if !negate {
        return Some(call);
    }
    let trivia = leading_token(&call).and_then(|token| token.free_floating);
    set_leading_trivia(arena, &mut call, None);
    Some(
        ExprBooleanNot {
            exclamation_tkn: Some(tokens::with_trivia(arena, tokens::char_token(arena, b'!'), trivia)),
            expr: Some(call),
            ..Default::default()
        }
        .node(arena),
    )
}

/// Takes the `array_search()` call compared against the `false` literal, in
/// either operand order.
fn compared_call<'a>(arena: &'a Arena, left: &mut Option<Node<'a>>, right: &mut Option<Node<'a>>) -> Option<Node<'a>> {
    let (Some(left_node), Some(right_node)) = (left.as_ref(), right.as_ref()) else {
        return None;
    };
    if is_array_search(left_node) && is_constant(right_node, "false") {
        return left.take();
    }
    if is_array_search(right_node) && is_constant(left_node, "false") {
        let mut call = right.take()?;
        if let Some(left_node) = left.as_ref() {
            adopt_leading_trivia(arena, &mut call, left_node);
        }
        return Some(call);
    }
    None
}

fn is_array_search(node: &Node<'_>) -> bool {
    named(node, "array_search", 2).is_some() || named(node, "array_search", 3).is_some()
}

fn rename<'a>(arena: &'a Arena, call: &mut Node<'a>) {
    let Node::ExprFunctionCall(call) = call else {
        return;
    };
    let parts = match call.function.as_mut() {
        Some(Node::Name(name)) => name.parts.as_deref_mut(),
        Some(Node::NameFullyQualified(name)) => name.parts.as_deref_mut(),
        _ => None,
    };
    if let Some([Node::NamePart(part)]) = parts {
        if let Some(token) = part.string_tkn {
            part.string_tkn = Some(tokens::with_value(arena, token, "in_array"));
        }
        part.value = Some(b"in_array");
    }
}

#[cfg(test)]
mod tests {
    use super::SimplifyArraySearch;
    use rustor_base::testing::assert_rule;

    #[test]
    fn applies() {
        let cases = [
            // rewrites a not identical false to in_array
            (
                "<?php
$found = array_search('a', $items) !== false;",
                "<?php
$found = in_array('a', $items);",
            ),
            // keeps the strict flag
            (
                "<?php
$found = array_search('a', $items, true) !== false;",
                "<?php
$found = in_array('a', $items, true);",
            ),
            // negates an identical false
            (
                "<?php
$missing = array_search($needle, $items) === false;",
                "<?php
$missing = !in_array($needle, $items);",
            ),
            // handles false on the left
            (
                "<?php
$missing = false === array_search($needle, $items, $strict);",
                "<?php
$missing = !in_array($needle, $items, $strict);",
            ),
            // keeps a loose comparison
            (
                "<?php
$found = array_search('a', $items) != false;",
                "<?php
$found = array_search('a', $items) != false;",
            ),
            // keeps a comparison against zero
            (
                "<?php
$first = array_search('a', $items) === 0;",
                "<?php
$first = array_search('a', $items) === 0;",
            ),
        ];
        for (source, expected) in cases {
            assert_rule(&SimplifyArraySearch, source, expected);
        }
    }
}
