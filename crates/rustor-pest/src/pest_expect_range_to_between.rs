//! Expects a number to be in a range instead of comparing it with both ends -
//! port of Rector's ExpectRangeToBetweenRector.

use std::sync::Arc;

use php_parser::ast::{Arena, ExprMethodCall, Node};

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::flow::TypeMap;
use rustor_base::rule::internal::nodewalk::token_text;
use rustor_base::rule::internal::pest::{
    boolean_matcher, expected_value, expected_value_mut, is_comparable, is_repeatable, replace_matcher, replace_value,
    rewrite_last_matchers,
};
use rustor_base::rule::internal::snippet::{parse_expression, print};
use rustor_base::rule::internal::spaceship::unwrap;

/// Turns `expect($total >= 1 && $total <= 5)->toBeTrue()` into `expect($total)->toBeBetween(1, 5)`.
#[derive(Default)]
pub struct PestExpectRangeToBetween {
    signatures: Option<Arc<Collector>>,
    registry: Option<Arc<Registry>>,
}

impl PestExpectRangeToBetween {
    pub fn new() -> Self {
        Self::default()
    }

    /// Also types the calls and dates by the collected classes and functions.
    pub fn with_project(signatures: Arc<Collector>, registry: Arc<Registry>) -> Self {
        PestExpectRangeToBetween {
            signatures: Some(signatures),
            registry: Some(registry),
        }
    }
}

impl Rule for PestExpectRangeToBetween {
    fn name(&self) -> &'static str {
        "pest-expect-range-to-between"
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
    let Node::ExprBinaryBooleanAnd(range) = unwrap(expected_value(call)?) else {
        return None;
    };
    let (left, right) = (range.left.as_ref()?, range.right.as_ref()?);
    let (value, lowest, highest) = ends(left, right).or_else(|| ends(right, left))?;
    if !is_comparable(lowest, flow, registry) || !is_comparable(highest, flow, registry) {
        return None;
    }
    let value = parse_expression(arena, &print(value))?;
    let ends = vec![
        parse_expression(arena, &print(lowest))?,
        parse_expression(arena, &print(highest))?,
    ];
    replace_value(arena, expected_value_mut(call)?, value);
    replace_matcher(arena, call, "toBeBetween", ends, !is_true);
    Some(())
}

/// The value both checks compare, with the lowest and the highest it may be.
fn ends<'t, 'a>(lower: &'t Node<'a>, upper: &'t Node<'a>) -> Option<(&'t Node<'a>, &'t Node<'a>, &'t Node<'a>)> {
    let (value, lowest) = greater_and_smaller(lower)?;
    let (highest, same_value) = greater_and_smaller(upper)?;
    (is_repeatable(value) && token_text(value) == token_text(same_value)).then_some((value, lowest, highest))
}

fn greater_and_smaller<'t, 'a>(check: &'t Node<'a>) -> Option<(&'t Node<'a>, &'t Node<'a>)> {
    match unwrap(check) {
        Node::ExprBinaryGreaterOrEqual(binary) => Some((unwrap(binary.left.as_ref()?), unwrap(binary.right.as_ref()?))),
        Node::ExprBinarySmallerOrEqual(binary) => Some((unwrap(binary.right.as_ref()?), unwrap(binary.left.as_ref()?))),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::PestExpectRangeToBetween;
    use rustor_base::testing::assert_rule;

    #[test]
    fn checks_the_range_with_the_matcher() {
        assert_rule(
            &PestExpectRangeToBetween::new(),
            "<?php
it('checks a range', function (int $total, float $price, int $min, int $max, DateTimeImmutable $now, DateTimeImmutable $start) {
    expect($total >= 1 && $total <= 5)->toBeTrue();
    expect($total <= 5 && $total >= 1)->toBeFalse('out of range');
    expect((1 <= $total) && ($total <= 5))->toBeTrue();
    expect($min <= $price && $price <= $max)->toBeTrue();
    expect($now >= $start && $now <= new DateTime())->toBeTrue();
    expect($this->total >= 1 && $this->total <= 5)->toBeTrue();
});",
            "<?php
it('checks a range', function (int $total, float $price, int $min, int $max, DateTimeImmutable $now, DateTimeImmutable $start) {
    expect($total)->toBeBetween(1, 5);
    expect($total)->not->toBeBetween(1, 5, 'out of range');
    expect($total)->toBeBetween(1, 5);
    expect($price)->toBeBetween($min, $max);
    expect($now)->toBeBetween($start, new DateTime());
    expect($this->total)->toBeBetween(1, 5);
});",
        );
    }

    #[test]
    fn leaves_other_ranges_untouched() {
        let source = "<?php
it('keeps other ranges', function (int $total, int $other, string $version, $unknown) {
    expect($total > 1 && $total < 5)->toBeTrue();
    expect($total >= 1 && $total < 5)->toBeTrue();
    expect($total >= 1 && $other <= 5)->toBeTrue();
    expect($total >= 1 && $total >= 5)->toBeTrue();
    expect($total >= 1 || $total <= 5)->toBeTrue();
    expect($version >= '1.0' && $version <= '2.0')->toBeTrue();
    expect($total >= $unknown && $total <= 5)->toBeTrue();
    expect(random_int(0, 9) >= 1 && random_int(0, 9) <= 5)->toBeTrue();
    expect($total >= 1 && $total <= 5)->toBeTrue()->toBeBool();
});";
        assert_rule(&PestExpectRangeToBetween::new(), source, source);
    }
}
