//! Expects a string to contain, start with or match another one instead of
//! checking it with a function - port of Rector's ExpectStringFunctionToMatcherRector.

use std::sync::Arc;

use php_parser::ast::{Arena, ExprMethodCall, Node};

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::{positional_arguments, string_value};
use rustor_base::rule::internal::flow::{Kind, TypeMap};
use rustor_base::rule::internal::nodeutil::{identifier_name, is_int_literal, move_leading_trivia};
use rustor_base::rule::internal::pest::{
    boolean_matcher, expected_value, expected_value_mut, function_arguments, rename_method, replace_matcher,
    replace_value, rewrite_last_matchers, take_function_arguments,
};

const CTYPE_MATCHERS: &[(&str, &str)] = &[
    ("ctype_alnum", "toBeAlphaNumeric"),
    ("ctype_alpha", "toBeAlpha"),
    ("ctype_digit", "toBeDigits"),
    ("ctype_lower", "toBeLowercase"),
    ("ctype_upper", "toBeUppercase"),
];

const AFFIX_MATCHERS: &[(&str, &str)] = &[("str_ends_with", "toEndWith"), ("str_starts_with", "toStartWith")];

/// Turns `expect(str_contains($title, 'Pest'))->toBeTrue()` into `expect($title)->toContain('Pest')`.
#[derive(Default)]
pub struct PestExpectStringFunctionToMatcher {
    signatures: Option<Arc<Collector>>,
}

impl PestExpectStringFunctionToMatcher {
    pub fn new() -> Self {
        Self::default()
    }

    /// Also types the calls by the return type the collected classes and functions declare.
    pub fn with_signatures(signatures: Arc<Collector>) -> Self {
        PestExpectStringFunctionToMatcher {
            signatures: Some(signatures),
        }
    }
}

impl Rule for PestExpectStringFunctionToMatcher {
    fn name(&self) -> &'static str {
        "pest-expect-string-function-to-matcher"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let flow = context.types(root, self.signatures.as_deref());
        rewrite_last_matchers(root, &mut |call| {
            rewrite_boolean_matcher(context.arena, call, &flow).is_some()
                || rewrite_preg_match(context.arena, call, &flow).is_some()
        })
    }
}

fn rewrite_boolean_matcher<'a>(arena: &'a Arena, call: &mut ExprMethodCall<'a>, flow: &TypeMap) -> Option<()> {
    let is_true = boolean_matcher(call)?;
    let has_message = call.args.as_ref().is_some_and(|arguments| !arguments.is_empty());
    let matcher = matcher_of(expected_value(call)?, has_message, flow)?;
    let slot = expected_value_mut(call)?;
    let mut arguments = take_function_arguments(slot).into_iter();
    replace_value(arena, slot, arguments.next()?);
    replace_matcher(arena, call, matcher, arguments.collect(), !is_true);
    Some(())
}

/// The matcher of a check of strings only, as the matchers check other values differently.
fn matcher_of(check: &Node<'_>, has_message: bool, flow: &TypeMap) -> Option<&'static str> {
    let are_strings = |arguments: &[&Node<'_>], count: usize| {
        arguments.len() == count && arguments.iter().all(|argument| flow.kind(argument) == Kind::String)
    };
    for (function, matcher) in CTYPE_MATCHERS {
        if let Some(arguments) = function_arguments(check, &[function]) {
            return are_strings(&arguments, 1).then_some(matcher);
        }
    }
    if let Some(arguments) = function_arguments(check, &["str_contains"]) {
        // toContain() takes only needles, no message
        return (!has_message && are_strings(&arguments, 2)).then_some("toContain");
    }
    for (function, matcher) in AFFIX_MATCHERS {
        if let Some(arguments) = function_arguments(check, &[function]) {
            // PHPUnit rejects an empty prefix or suffix, where str_starts_with() is true
            return (are_strings(&arguments, 2) && is_non_empty_string(arguments[1])).then_some(matcher);
        }
    }
    None
}

/// Whether the expression is a string literal with text, or a concatenation with one.
fn is_non_empty_string(expr: &Node<'_>) -> bool {
    if let Node::ExprBinaryConcat(concat) = expr {
        return [&concat.left, &concat.right]
            .into_iter()
            .flatten()
            .any(is_non_empty_string);
    }
    string_value(expr).is_some_and(|value| !value.is_empty())
}

/// Turns `expect(preg_match($pattern, $text))->toBe(1)` into `expect($text)->toMatch($pattern)`.
fn rewrite_preg_match<'a>(arena: &'a Arena, call: &mut ExprMethodCall<'a>, flow: &TypeMap) -> Option<()> {
    if !identifier_name(call.method.as_ref())?.eq_ignore_ascii_case("toBe") {
        return None;
    }
    let expected = positional_arguments(call.args.as_deref()?)?;
    if expected.len() > 2 || !is_int_literal(expected.first()?.expr.as_ref()?, "1") {
        return None;
    }
    // the matches or flags arguments read more than a match
    let arguments = function_arguments(expected_value(call)?, &["preg_match"])?;
    if arguments.len() != 2 || arguments.iter().any(|argument| flow.kind(argument) != Kind::String) {
        return None;
    }
    let slot = expected_value_mut(call)?;
    let mut arguments = take_function_arguments(slot).into_iter();
    let (mut pattern, subject) = (arguments.next()?, arguments.next()?);
    replace_value(arena, slot, subject);
    let Node::Argument(one) = call.args.as_mut()?.first_mut()? else {
        return None;
    };
    move_leading_trivia(arena, one.expr.as_ref()?, &mut pattern);
    one.expr = Some(pattern);
    rename_method(arena, call, "toMatch");
    Some(())
}

#[cfg(test)]
mod tests {
    use super::PestExpectStringFunctionToMatcher;
    use rustor_base::testing::assert_rule;

    #[test]
    fn checks_the_string_with_the_matcher() {
        assert_rule(
            &PestExpectStringFunctionToMatcher::new(),
            r"<?php
it('checks strings', function (string $title, string $code, string $path, string $suffix) {
    expect(str_contains($title, 'Pest'))->toBeTrue();
    expect(str_contains($title, 'PHPUnit'))->toBeFalse();
    expect(str_starts_with($path, '/tmp'))->toBeFalse('not a temp path');
    expect(str_ends_with($path, '.php'))->toBeTrue();
    expect(str_ends_with($path, '.' . $suffix))->toBeTrue();
    expect(preg_match('/^\d+$/', $code))->toBe(1);
    expect(preg_match('/^\d+$/', $title))->not->toBe(1, 'no number');
    expect(ctype_digit($code))->toBeTrue();
    expect(ctype_alpha($title))->toBeFalse();
    expect(ctype_alnum($code))->toBeTrue();
    expect(ctype_upper($code))->toBeTrue();
    expect(ctype_lower($code))->toBeTrue();
});",
            r"<?php
it('checks strings', function (string $title, string $code, string $path, string $suffix) {
    expect($title)->toContain('Pest');
    expect($title)->not->toContain('PHPUnit');
    expect($path)->not->toStartWith('/tmp', 'not a temp path');
    expect($path)->toEndWith('.php');
    expect($path)->toEndWith('.' . $suffix);
    expect($code)->toMatch('/^\d+$/');
    expect($title)->not->toMatch('/^\d+$/', 'no number');
    expect($code)->toBeDigits();
    expect($title)->not->toBeAlpha();
    expect($code)->toBeAlphaNumeric();
    expect($code)->toBeUppercase();
    expect($code)->toBeLowercase();
});",
        );
    }

    #[test]
    fn leaves_checks_a_matcher_reads_differently_untouched() {
        let source = r"<?php
it('keeps checks', function (string $title, string $suffix, int $code, ?string $name) {
    expect(str_contains($title, 'Pest'))->toBeTrue('mentions Pest');
    expect(str_ends_with($title, $suffix))->toBeTrue();
    expect(str_ends_with($title, ''))->toBeTrue();
    expect(str_contains($name, 'Tom'))->toBeTrue();
    expect(preg_match('/^\d+$/', $name))->toBe(1);
    expect(ctype_digit($code))->toBeTrue();
    expect(preg_match('/^(\d+)$/', $title, $matches))->toBe(1);
    expect(preg_match('/^\d+$/', $title))->toBe(0);
});";
        assert_rule(&PestExpectStringFunctionToMatcher::new(), source, source);
    }
}
