//! Expects a number to be greater or less than another instead of comparing
//! them - port of Rector's ExpectComparisonToMatcherRector.

use std::sync::Arc;

use php_parser::ast::{Arena, ExprMethodCall, Node};

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::flow::{Atom, TypeMap};
use rustor_base::rule::internal::nodeutil::move_leading_trivia;
use rustor_base::rule::internal::pest::{
    boolean_matcher, expected_value, expected_value_mut, function_arguments, is_literal, is_number, replace_matcher,
    replace_value, rewrite_last_matchers, take_function_arguments,
};

/// Turns `expect($total > 100)->toBeTrue()` into `expect($total)->toBeGreaterThan(100)`.
#[derive(Default)]
pub struct PestExpectComparisonToMatcher {
    signatures: Option<Arc<Collector>>,
    registry: Option<Arc<Registry>>,
}

impl PestExpectComparisonToMatcher {
    pub fn new() -> Self {
        Self::default()
    }

    /// Also types the calls and dates by the collected classes and functions.
    pub fn with_project(signatures: Arc<Collector>, registry: Arc<Registry>) -> Self {
        PestExpectComparisonToMatcher {
            signatures: Some(signatures),
            registry: Some(registry),
        }
    }
}

impl Rule for PestExpectComparisonToMatcher {
    fn name(&self) -> &'static str {
        "pest-expect-comparison-to-matcher"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let flow = context.types(root, self.signatures.as_deref());
        let empty = Registry::new();
        let registry = self.registry.as_deref().unwrap_or(&empty);
        rewrite_last_matchers(root, &mut |call| {
            rewrite_matcher(context.arena, call, &flow, registry).is_some()
        })
    }
}

fn rewrite_matcher<'a>(
    arena: &'a Arena,
    call: &mut ExprMethodCall<'a>,
    flow: &TypeMap,
    registry: &Registry,
) -> Option<()> {
    let is_true = boolean_matcher(call)?;
    let (left, right, matcher, flipped) = sides(expected_value(call)?)?;
    if matcher == "toBeLessThanOrEqual" && is_delta(left, right, flow) {
        let slot = expected_value_mut(call)?;
        let (mut abs, delta) = take_sides(slot)?;
        let Node::ExprBinaryMinus(difference) = take_function_arguments(&mut abs).pop()? else {
            return None;
        };
        let (actual, expected) = (difference.left.take()?, difference.right.take()?);
        replace_value(arena, &mut abs, actual);
        *slot = abs;
        replace_matcher(arena, call, "toEqualWithDelta", vec![expected, delta], !is_true);
        return Some(());
    }
    let is_flipped = is_literal(left);
    // the matchers take a number or a date to compare with
    if !is_comparable(if is_flipped { left } else { right }, flow, registry) {
        return None;
    }
    let slot = expected_value_mut(call)?;
    let (left, mut right) = take_sides(slot)?;
    let (expected, matcher) = if is_flipped {
        move_leading_trivia(arena, &left, &mut right);
        *slot = right;
        (left, flipped)
    } else {
        *slot = left;
        (right, matcher)
    };
    replace_matcher(arena, call, matcher, vec![expected], !is_true);
    Some(())
}

/// The sides of a comparison, its matcher and the one of the same comparison read from the other side.
fn sides<'t, 'a>(comparison: &'t Node<'a>) -> Option<(&'t Node<'a>, &'t Node<'a>, &'static str, &'static str)> {
    let (left, right, matcher, flipped) = match comparison {
        Node::ExprBinaryGreater(binary) => (&binary.left, &binary.right, "toBeGreaterThan", "toBeLessThan"),
        Node::ExprBinaryGreaterOrEqual(binary) => (
            &binary.left,
            &binary.right,
            "toBeGreaterThanOrEqual",
            "toBeLessThanOrEqual",
        ),
        Node::ExprBinarySmaller(binary) => (&binary.left, &binary.right, "toBeLessThan", "toBeGreaterThan"),
        Node::ExprBinarySmallerOrEqual(binary) => (
            &binary.left,
            &binary.right,
            "toBeLessThanOrEqual",
            "toBeGreaterThanOrEqual",
        ),
        _ => return None,
    };
    Some((left.as_ref()?, right.as_ref()?, matcher, flipped))
}

fn take_sides<'a>(comparison: &mut Node<'a>) -> Option<(Node<'a>, Node<'a>)> {
    match comparison {
        Node::ExprBinaryGreater(binary) => Some((binary.left.take()?, binary.right.take()?)),
        Node::ExprBinaryGreaterOrEqual(binary) => Some((binary.left.take()?, binary.right.take()?)),
        Node::ExprBinarySmaller(binary) => Some((binary.left.take()?, binary.right.take()?)),
        Node::ExprBinarySmallerOrEqual(binary) => Some((binary.left.take()?, binary.right.take()?)),
        _ => None,
    }
}

fn is_comparable(expected: &Node<'_>, flow: &TypeMap, registry: &Registry) -> bool {
    flow.documented(expected).is_some_and(|known| {
        !known.is_never()
            && known.atoms().iter().all(|atom| match atom.base() {
                Atom::Int | Atom::Float => true,
                Atom::Class(name) => registry.is_subtype_of(&name, "DateTimeInterface"),
                _ => false,
            })
    })
}

/// Whether the sides are `abs($a - $b) <= $delta` of numbers, as toEqualWithDelta() passes on the exact delta too.
fn is_delta(left: &Node<'_>, right: &Node<'_>, flow: &TypeMap) -> bool {
    let is_number = |expr: Option<&Node<'_>>| expr.and_then(|expr| flow.documented(expr)).is_some_and(is_number);
    function_arguments(left, &["abs"]).is_some_and(|arguments| {
        matches!(arguments[..], [Node::ExprBinaryMinus(difference)]
            if is_number(difference.left.as_ref()) && is_number(difference.right.as_ref()))
    }) && is_number(Some(right))
}

#[cfg(test)]
mod tests {
    use super::PestExpectComparisonToMatcher;
    use rustor_base::testing::assert_rule;

    #[test]
    fn compares_with_the_matcher() {
        assert_rule(
            &PestExpectComparisonToMatcher::new(),
            "<?php
it('compares', function (int $total, float $price, DateTimeImmutable $now, DateTimeImmutable $deadline) {
    expect($total > 100)->toBeTrue();
    expect($total >= 100)->toBeTrue('at least 100');
    expect(10 < $total)->toBeTrue();
    expect($total <= $price)->toBeFalse();
    expect($now < $deadline)->toBeTrue();
    expect(abs($price - 9.99) <= 0.01)->toBeTrue();
    expect(abs($price - $total) <= 1)->toBeFalse();
    expect(abs($price - 9.99) <= 0.01)->toBeTrue('close');
    // a strict delta check stays a comparison
    expect(abs($price - 9.99) < 0.01)->toBeTrue();
});",
            "<?php
it('compares', function (int $total, float $price, DateTimeImmutable $now, DateTimeImmutable $deadline) {
    expect($total)->toBeGreaterThan(100);
    expect($total)->toBeGreaterThanOrEqual(100, 'at least 100');
    expect($total)->toBeGreaterThan(10);
    expect($total)->not->toBeLessThanOrEqual($price);
    expect($now)->toBeLessThan($deadline);
    expect($price)->toEqualWithDelta(9.99, 0.01);
    expect($price)->not->toEqualWithDelta($total, 1);
    expect($price)->toEqualWithDelta(9.99, 0.01, 'close');
    // a strict delta check stays a comparison
    expect(abs($price - 9.99))->toBeLessThan(0.01);
});",
        );
    }

    #[test]
    fn leaves_comparisons_a_matcher_reads_differently_untouched() {
        let source = "<?php
it('keeps comparisons', function (float $price, string $version, array $items, $unknown, int $total) {
    expect($version > '1.0')->toBeTrue();
    expect($items > [])->toBeTrue();
    expect($price > $unknown)->toBeTrue();
    expect($price > 1)->toBeTrue()->toBeBool();
    expect($total == 100)->toBeTrue();
    expect($total <=> 100)->toBe(1);
});";
        assert_rule(&PestExpectComparisonToMatcher::new(), source, source);
    }
}
