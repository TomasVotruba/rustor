//! Expects the items to have a count instead of comparing count() - port of
//! Rector's ExpectCountToHaveCountRector.

use php_parser::ast::{Arena, ExprMethodCall, Node};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::positional_arguments;
use rustor_base::rule::internal::nodeutil::{identifier_name, move_leading_trivia};
use rustor_base::rule::internal::pest::{
    expected_value, expected_value_mut, is_function_call, rename_method, rewrite_last_matchers,
};

/// Turns `expect(count($items))->toBe(2)` into `expect($items)->toHaveCount(2)`.
pub struct PestExpectCountToHaveCount;

impl Rule for PestExpectCountToHaveCount {
    fn name(&self) -> &'static str {
        "pest-expect-count-to-have-count"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        rewrite_last_matchers(root, &mut |call| rewrite_to_be(context.arena, call).is_some())
    }
}

fn rewrite_to_be<'a>(arena: &'a Arena, call: &mut ExprMethodCall<'a>) -> Option<()> {
    if !identifier_name(call.method.as_ref())?.eq_ignore_ascii_case("toBe")
        || positional_arguments(call.args.as_deref()?)?.is_empty()
        || !is_plain_count(expected_value(call)?)
    {
        return None;
    }
    let count = expected_value_mut(call)?;
    let mut items = take_items(count)?;
    move_leading_trivia(arena, count, &mut items);
    *count = items;
    rename_method(arena, call, "toHaveCount");
    Some(())
}

/// Whether the node is count() with one argument, as with a mode it counts nested items too.
fn is_plain_count(node: &Node<'_>) -> bool {
    let Node::ExprFunctionCall(call) = node else {
        return false;
    };
    is_function_call(node, &["count"])
        && call
            .args
            .as_deref()
            .and_then(positional_arguments)
            .is_some_and(|arguments| arguments.len() == 1)
}

fn take_items<'a>(count: &mut Node<'a>) -> Option<Node<'a>> {
    let Node::ExprFunctionCall(call) = count else {
        return None;
    };
    match call.args.as_mut()?.first_mut()? {
        Node::Argument(argument) => argument.expr.take(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::PestExpectCountToHaveCount;
    use rustor_base::testing::assert_rule;

    #[test]
    fn expects_the_items_to_have_a_count() {
        assert_rule(
            &PestExpectCountToHaveCount,
            "<?php
expect(count($items))->toBe(2);
expect(count($this->getItems()))->toBe($expectedCount, 'some message');
expect(count($items))->not->toBe(0);",
            "<?php
expect($items)->toHaveCount(2);
expect($this->getItems())->toHaveCount($expectedCount, 'some message');
expect($items)->not->toHaveCount(0);",
        );
    }

    #[test]
    fn rewrites_each_value_of_a_chain() {
        assert_rule(
            &PestExpectCountToHaveCount,
            "<?php
expect(count($items))->toBe(2)
    ->and($name)->toBe('Tom')
    ->and(count($names))->toBe(1);",
            "<?php
expect($items)->toHaveCount(2)
    ->and($name)->toBe('Tom')
    ->and($names)->toHaveCount(1);",
        );
    }

    #[test]
    fn rewrites_an_arrow_function() {
        assert_rule(
            &PestExpectCountToHaveCount,
            "<?php\nit('works', fn () => expect(count($items))->toBe(2));",
            "<?php\nit('works', fn () => expect($items)->toHaveCount(2));",
        );
    }

    #[test]
    fn leaves_a_number_another_matcher_reads_untouched() {
        let source = "<?php
expect(count($items))->toBe(2)->toBeInt();
expect(count($items))->toBeInt()->toBe(2);";
        assert_rule(&PestExpectCountToHaveCount, source, source);
    }

    #[test]
    fn leaves_other_counts_and_matchers_untouched() {
        let source = "<?php
expect(count($items, COUNT_RECURSIVE))->toBe(2);
expect(count($items))->toBeGreaterThan(2);
expect($items->count())->toBe(2);
$matcher->and(count($items))->toBe(2);";
        assert_rule(&PestExpectCountToHaveCount, source, source);
    }
}
