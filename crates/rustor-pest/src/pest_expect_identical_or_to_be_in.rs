//! Expects a value to be in a list instead of comparing it with each item -
//! port of Rector's ExpectIdenticalOrToBeInRector.

use php_parser::ast::{Arena, ExprMethodCall, Node};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::token_text;
use rustor_base::rule::internal::pest::{
    boolean_matcher, expected_value, expected_value_mut, is_literal, is_repeatable, replace_matcher, replace_value,
    rewrite_last_matchers,
};
use rustor_base::rule::internal::snippet::{parse_expression, print};
use rustor_base::rule::internal::spaceship::unwrap;

/// Turns `expect($status === 'draft' || $status === 'published')->toBeTrue()` into
/// `expect($status)->toBeIn(['draft', 'published'])`.
pub struct PestExpectIdenticalOrToBeIn;

impl Rule for PestExpectIdenticalOrToBeIn {
    fn name(&self) -> &'static str {
        "pest-expect-identical-or-to-be-in"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        rewrite_last_matchers(root, &mut |call| rewrite_matcher(context.arena, call).is_some())
    }
}

fn rewrite_matcher<'a>(arena: &'a Arena, call: &mut ExprMethodCall<'a>) -> Option<()> {
    let is_true = boolean_matcher(call)?;
    let mut comparisons = Vec::new();
    collect_comparisons(expected_value(call)?, &mut comparisons)?;
    let (value, _) = *comparisons.first()?;
    if comparisons.len() < 2
        || !is_repeatable(value)
        || comparisons
            .iter()
            .any(|(other, _)| token_text(other) != token_text(value))
    {
        return None;
    }
    let constants: Vec<String> = comparisons.iter().map(|(_, constant)| print(constant)).collect();
    let list = parse_expression(arena, &format!("[{}]", constants.join(", ")))?;
    let value = parse_expression(arena, &print(value))?;
    replace_value(arena, expected_value_mut(call)?, value);
    replace_matcher(arena, call, "toBeIn", vec![list], !is_true);
    Some(())
}

/// Collects the value and the constant of each `===` joined by `||`, None when there is another check.
fn collect_comparisons<'t, 'a>(check: &'t Node<'a>, found: &mut Vec<(&'t Node<'a>, &'t Node<'a>)>) -> Option<()> {
    match unwrap(check) {
        Node::ExprBinaryBooleanOr(or) => {
            collect_comparisons(or.left.as_ref()?, found)?;
            collect_comparisons(or.right.as_ref()?, found)
        }
        Node::ExprBinaryIdentical(comparison) => {
            let (left, right) = (unwrap(comparison.left.as_ref()?), unwrap(comparison.right.as_ref()?));
            let (value, constant) = if is_constant(left) {
                (right, left)
            } else {
                (left, right)
            };
            is_constant(constant).then(|| found.push((value, constant)))
        }
        _ => None,
    }
}

fn is_constant(expr: &Node<'_>) -> bool {
    is_literal(expr) || matches!(expr, Node::ExprClassConstFetch(_))
}

#[cfg(test)]
mod tests {
    use super::PestExpectIdenticalOrToBeIn;
    use rustor_base::testing::assert_rule;

    #[test]
    fn checks_the_list_with_the_matcher() {
        assert_rule(
            &PestExpectIdenticalOrToBeIn,
            "<?php
it('checks one of values', function (string $status, ?int $code, Suit $suit) {
    expect($status === 'draft' || $status === 'published')->toBeTrue();
    expect($code === 1 || 2 === $code || ($code === null))->toBeFalse('unknown code');
    expect($suit === Suit::Hearts || $suit === Suit::Spades)->toBeTrue();
});",
            "<?php
it('checks one of values', function (string $status, ?int $code, Suit $suit) {
    expect($status)->toBeIn(['draft', 'published']);
    expect($code)->not->toBeIn([1, 2, null], 'unknown code');
    expect($suit)->toBeIn([Suit::Hearts, Suit::Spades]);
});",
        );
    }

    #[test]
    fn leaves_other_checks_untouched() {
        let source = "<?php
it('keeps other checks', function (string $status, string $other, array $items) {
    expect($status === 'draft' || $other === 'published')->toBeTrue();
    expect($status == 'draft' || $status == 'published')->toBeTrue();
    expect($status === 'draft' || $status !== 'published')->toBeTrue();
    expect($status === $other || $status === $items['status'])->toBeTrue();
    expect(next($items) === 'draft' || next($items) === 'published')->toBeTrue();
    expect($status === 'draft')->toBeTrue();
    expect($status === 'draft' || $status === 'published')->toBeTrue()->toBeBool();
});";
        assert_rule(&PestExpectIdenticalOrToBeIn, source, source);
    }
}
