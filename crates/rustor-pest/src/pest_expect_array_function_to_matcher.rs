//! Expects an array to contain an item, have a key or be a list instead of
//! checking it with a function - port of Rector's ExpectArrayFunctionToMatcherRector.

use std::sync::Arc;

use php_parser::ast::{Arena, ExprMethodCall, Node};

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::boolexpr::is_true;
use rustor_base::rule::internal::callarg::{positional_arguments, string_value};
use rustor_base::rule::internal::flow::{Kind, TypeMap};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::pest::{
    boolean_matcher, expected_value, expected_value_mut, function_arguments, rename_method, replace_matcher,
    replace_value, rewrite_last_matchers, take_function_arguments,
};

/// Turns `expect(in_array('admin', $roles, true))->toBeTrue()` into `expect($roles)->toContain('admin')`.
#[derive(Default)]
pub struct PestExpectArrayFunctionToMatcher {
    signatures: Option<Arc<Collector>>,
}

impl PestExpectArrayFunctionToMatcher {
    pub fn new() -> Self {
        Self::default()
    }

    /// Also types the calls by the return type the collected classes and functions declare.
    pub fn with_signatures(signatures: Arc<Collector>) -> Self {
        PestExpectArrayFunctionToMatcher {
            signatures: Some(signatures),
        }
    }
}

impl Rule for PestExpectArrayFunctionToMatcher {
    fn name(&self) -> &'static str {
        "pest-expect-array-function-to-matcher"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let flow = context.types(root, self.signatures.as_deref());
        rewrite_last_matchers(root, &mut |call| {
            rewrite_boolean_matcher(context.arena, call, &flow).is_some()
                || rewrite_same_size(context.arena, call).is_some()
        })
    }
}

fn rewrite_boolean_matcher<'a>(arena: &'a Arena, call: &mut ExprMethodCall<'a>, flow: &TypeMap) -> Option<()> {
    let is_true = boolean_matcher(call)?;
    let check = expected_value(call)?;
    let has_message = call.args.as_ref().is_some_and(|arguments| !arguments.is_empty());
    // toContain(), toHaveKey() and toHaveProperty() take no message in this place
    let matcher = if function_arguments(check, &["array_is_list"]).is_some_and(|arguments| arguments.len() == 1) {
        "toBeList"
    } else if has_message {
        return None;
    } else if is_strict_in_array(check, flow) {
        "toContain"
    } else if is_plain_key_check(check, flow) {
        "toHaveKey"
    } else if is_object_property_check(check, flow) {
        "toHaveProperty"
    } else {
        return None;
    };
    let slot = expected_value_mut(call)?;
    let mut arguments = take_function_arguments(slot);
    let (value, expected) = match matcher {
        "toBeList" => (arguments.pop()?, Vec::new()),
        "toHaveProperty" => (arguments.remove(0), arguments),
        _ => (arguments.remove(1), vec![arguments.remove(0)]),
    };
    replace_value(arena, slot, value);
    replace_matcher(arena, call, matcher, expected, !is_true);
    Some(())
}

/// A loose in_array() compares with ==, toContainEqual() with the PHPUnit comparator, so only a strict one matches.
fn is_strict_in_array(check: &Node<'_>, flow: &TypeMap) -> bool {
    function_arguments(check, &["in_array"]).is_some_and(|arguments| {
        // toContain() checks a string for a substring
        matches!(arguments[..], [_, items, strict] if is_true(strict) && flow.kind(items) == Kind::Array)
    })
}

/// toHaveKey() reads "a.b" as the key "b" in the array of key "a".
fn is_plain_key_check(check: &Node<'_>, flow: &TypeMap) -> bool {
    function_arguments(check, &["array_key_exists"]).is_some_and(|arguments| {
        let [key, items] = arguments[..] else {
            return false;
        };
        let is_plain_key = match string_value(key) {
            Some(value) => !value.contains(&b'.'),
            None => flow.kind(key) == Kind::Int,
        };
        is_plain_key && flow.kind(items) == Kind::Array
    })
}

/// property_exists() also takes a class name.
fn is_object_property_check(check: &Node<'_>, flow: &TypeMap) -> bool {
    function_arguments(check, &["property_exists"]).is_some_and(|arguments| {
        matches!(arguments[..], [object, property]
            if flow.kind(object) == Kind::Object && flow.kind(property) == Kind::String)
    })
}

/// Turns `expect(count($items))->toBe(count($expected))` into `expect($items)->toHaveSameSize($expected)`.
fn rewrite_same_size<'a>(arena: &'a Arena, call: &mut ExprMethodCall<'a>) -> Option<()> {
    if !identifier_name(call.method.as_ref())?.eq_ignore_ascii_case("toBe") {
        return None;
    }
    let expected = positional_arguments(call.args.as_deref()?)?;
    if expected.len() > 2 || !is_plain_count(expected.first()?.expr.as_ref()?) || !is_plain_count(expected_value(call)?)
    {
        return None;
    }
    unwrap_count(arena, expected_value_mut(call)?)?;
    let Node::Argument(expected) = call.args.as_mut()?.first_mut()? else {
        return None;
    };
    unwrap_count(arena, expected.expr.as_mut()?)?;
    rename_method(arena, call, "toHaveSameSize");
    Some(())
}

/// Whether the node is count() with one argument, as with a mode it counts nested items too.
fn is_plain_count(node: &Node<'_>) -> bool {
    function_arguments(node, &["count"]).is_some_and(|arguments| arguments.len() == 1)
}

fn unwrap_count<'a>(arena: &'a Arena, count: &mut Node<'a>) -> Option<()> {
    let items = take_function_arguments(count).pop()?;
    replace_value(arena, count, items);
    Some(())
}

#[cfg(test)]
mod tests {
    use super::PestExpectArrayFunctionToMatcher;
    use rustor_base::testing::assert_rule;

    #[test]
    fn checks_the_array_with_the_matcher() {
        assert_rule(
            &PestExpectArrayFunctionToMatcher::new(),
            "<?php
it('checks arrays', function (array $roles, array $user, array $items, array $expected, stdClass $config, int $id) {
    expect(in_array('admin', $roles, true))->toBeTrue();
    expect(in_array('guest', $roles, true))->toBeFalse();
    expect(array_key_exists('id', $user))->toBeTrue();
    expect(array_key_exists($id, $items))->toBeFalse();
    expect(property_exists($config, 'debug'))->toBeTrue();
    expect(array_is_list($items))->toBeTrue('a list');
    expect(count($items))->toBe(count($expected));
    expect(count($items))->not->toBe(count($roles), 'different size');
});",
            "<?php
it('checks arrays', function (array $roles, array $user, array $items, array $expected, stdClass $config, int $id) {
    expect($roles)->toContain('admin');
    expect($roles)->not->toContain('guest');
    expect($user)->toHaveKey('id');
    expect($items)->not->toHaveKey($id);
    expect($config)->toHaveProperty('debug');
    expect($items)->toBeList('a list');
    expect($items)->toHaveSameSize($expected);
    expect($items)->not->toHaveSameSize($roles, 'different size');
});",
        );
    }

    #[test]
    fn leaves_checks_a_matcher_reads_differently_untouched() {
        let source = "<?php
it('keeps checks', function (array $roles, array $user, string $key, string $class, iterable $values) {
    expect(in_array('admin', $roles))->toBeTrue();
    expect(in_array('admin', $roles, false))->toBeTrue();
    expect(in_array('admin', $values, true))->toBeTrue();
    expect(array_key_exists('address.city', $user))->toBeTrue();
    expect(array_key_exists($key, $user))->toBeTrue();
    expect(property_exists($class, 'debug'))->toBeTrue();
    expect(in_array('admin', $roles, true))->toBeTrue('is admin');
    expect(count($roles, COUNT_RECURSIVE))->toBe(count($user));
});";
        assert_rule(&PestExpectArrayFunctionToMatcher::new(), source, source);
    }
}
