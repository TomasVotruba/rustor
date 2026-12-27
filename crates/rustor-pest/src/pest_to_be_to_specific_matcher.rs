//! Uses toBeTrue(), toBeFalse() and toBeNull() instead of toBe() with the
//! constant - port of Rector's ToBeToSpecificMatcherRector.

use php_parser::ast::{ExprMethodCall, Node};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::positional_arguments;
use rustor_base::rule::internal::funccall::is_constant;
use rustor_base::rule::internal::nodeutil::move_leading_trivia;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::pest::{is_rooted_in_expect, method_call_named, rename_method};

/// Turns `expect($isActive)->toBe(true)` into `expect($isActive)->toBeTrue()`.
pub struct PestToBeToSpecificMatcher;

impl Rule for PestToBeToSpecificMatcher {
    fn name(&self) -> &'static str {
        "pest-to-be-to-specific-matcher"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let matcher = method_call_named(node, &["toBe"])
                .filter(|call| call.var.as_ref().is_some_and(is_rooted_in_expect))
                .and_then(specific_matcher);
            if let Some(matcher) = matcher
                && let Node::ExprMethodCall(call) = node
                && let Some(arguments) = call.args.as_mut()
            {
                let constant = arguments.remove(0);
                // the message stays
                if let Some(message) = arguments.first_mut() {
                    move_leading_trivia(arena, &constant, message);
                }
                if let Some(separators) = call.separator_tkns.as_mut()
                    && !separators.is_empty()
                {
                    separators.remove(0);
                }
                rename_method(arena, call, matcher);
                changed = true;
            }
            true
        });
        changed
    }
}

/// The matcher for the constant toBe() is called with.
fn specific_matcher(call: &ExprMethodCall<'_>) -> Option<&'static str> {
    let arguments = positional_arguments(call.args.as_deref()?)?;
    let expected = arguments.first()?.expr.as_ref()?;
    [("true", "toBeTrue"), ("false", "toBeFalse"), ("null", "toBeNull")]
        .into_iter()
        .find_map(|(constant, matcher)| is_constant(expected, constant).then_some(matcher))
}

#[cfg(test)]
mod tests {
    use super::PestToBeToSpecificMatcher;
    use rustor_base::testing::assert_rule;

    #[test]
    fn uses_the_matcher_of_the_constant() {
        assert_rule(
            &PestToBeToSpecificMatcher,
            "<?php
expect($isActive)->toBe(true);
expect($isActive)->toBe(FALSE, 'some message');
expect($item)->not->toBe(null);",
            "<?php
expect($isActive)->toBeTrue();
expect($isActive)->toBeFalse('some message');
expect($item)->not->toBeNull();",
        );
    }

    #[test]
    fn uses_the_matcher_along_a_chain() {
        assert_rule(
            &PestToBeToSpecificMatcher,
            "<?php
expect($name)->toBe('Tom')
    ->and($isActive)->toBe(true)
    ->and($item)->toBe(null);",
            "<?php
expect($name)->toBe('Tom')
    ->and($isActive)->toBeTrue()
    ->and($item)->toBeNull();",
        );
    }

    #[test]
    fn leaves_another_object_untouched() {
        assert_rule(
            &PestToBeToSpecificMatcher,
            "<?php\n$matcher->toBe(true);",
            "<?php\n$matcher->toBe(true);",
        );
    }

    #[test]
    fn leaves_another_value_or_a_named_argument_untouched() {
        let source = "<?php
expect($count)->toBe(1);
expect($isActive)->toBe($expected);
expect($isActive)->toEqual(true);
expect($isActive)->toBe(expected: true);
expect($isActive)->toBe(true, message: 'some message');
expect($isActive)->toBe(...);";
        assert_rule(&PestToBeToSpecificMatcher, source, source);
    }
}
