//! Expects a type instead of checking it with is_*(), instanceof or empty() -
//! port of Rector's ExpectTypeCheckToMatcherRector.

use std::sync::Arc;

use php_parser::ast::{Arena, ExprClassConstFetch, ExprMethodCall, IntoNode, Node};
use php_parser::token::TokenId;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classsignature::Collector;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::flow::{Atom, Kind, TypeMap};
use rustor_base::rule::internal::nativeclass;
use rustor_base::rule::internal::nodeutil::identifier;
use rustor_base::rule::internal::pest::{
    boolean_matcher, expected_value, expected_value_mut, function_arguments, replace_matcher, replace_value,
    rewrite_last_matchers, take_function_arguments,
};
use rustor_base::rule::internal::tokens;

/// The matcher of each function that takes any value. is_resource() is left out, as toBeResource() also passes for a
/// closed resource.
const MATCHERS: &[(&str, &str)] = &[
    ("is_array", "toBeArray"),
    ("is_bool", "toBeBool"),
    ("is_callable", "toBeCallable"),
    ("is_double", "toBeFloat"),
    ("is_float", "toBeFloat"),
    ("is_int", "toBeInt"),
    ("is_integer", "toBeInt"),
    ("is_iterable", "toBeIterable"),
    ("is_long", "toBeInt"),
    ("is_null", "toBeNull"),
    ("is_numeric", "toBeNumeric"),
    ("is_object", "toBeObject"),
    ("is_scalar", "toBeScalar"),
    ("is_string", "toBeString"),
];

/// The matchers that accept only a value of the type the function takes.
const TYPED_MATCHERS: &[(&str, &str, Kind)] = &[
    // is_file() is left out, as toBeFile() checks with file_exists()
    ("file_exists", "toBeFile", Kind::String),
    ("is_dir", "toBeDirectory", Kind::String),
    ("is_infinite", "toBeInfinite", Kind::Float),
    ("is_nan", "toBeNan", Kind::Float),
];

/// Turns `expect(is_string($name))->toBeTrue()` into `expect($name)->toBeString()`.
#[derive(Default)]
pub struct PestExpectTypeCheckToMatcher {
    signatures: Option<Arc<Collector>>,
}

impl PestExpectTypeCheckToMatcher {
    pub fn new() -> Self {
        Self::default()
    }

    /// Also types the calls by the return type the collected classes and functions declare.
    pub fn with_signatures(signatures: Arc<Collector>) -> Self {
        PestExpectTypeCheckToMatcher {
            signatures: Some(signatures),
        }
    }
}

impl Rule for PestExpectTypeCheckToMatcher {
    fn name(&self) -> &'static str {
        "pest-expect-type-check-to-matcher"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let flow = context.types(root, self.signatures.as_deref());
        rewrite_last_matchers(root, &mut |call| {
            rewrite_matcher(context.arena, call, &flow, self.signatures.as_deref()).is_some()
        })
    }
}

fn rewrite_matcher<'a>(
    arena: &'a Arena,
    call: &mut ExprMethodCall<'a>,
    flow: &TypeMap,
    signatures: Option<&Collector>,
) -> Option<()> {
    let is_true = boolean_matcher(call)?;
    let matcher = matcher_of(expected_value(call)?, flow, signatures)?;
    let slot = expected_value_mut(call)?;
    let mut arguments = Vec::new();
    match slot {
        Node::ExprInstanceOf(check) => {
            arguments.push(class_constant(arena, check.class.take()?));
            *slot = check.expr.take()?;
        }
        Node::ExprEmpty(check) => {
            let value = check.expr.take()?;
            replace_value(arena, slot, value);
        }
        check => {
            let value = take_function_arguments(check).pop()?;
            replace_value(arena, check, value);
        }
    }
    replace_matcher(arena, call, matcher, arguments, !is_true);
    Some(())
}

fn matcher_of(check: &Node<'_>, flow: &TypeMap, signatures: Option<&Collector>) -> Option<&'static str> {
    match check {
        Node::ExprInstanceOf(check) => {
            // toBeInstanceOf() fails on a missing class, where instanceof is only false
            return class_exists(check.class.as_ref()?, signatures).then_some("toBeInstanceOf");
        }
        Node::ExprEmpty(check) => return is_empty_matchable(check.expr.as_ref()?, flow).then_some("toBeEmpty"),
        _ => {}
    }
    for (function, matcher) in MATCHERS {
        if let Some(arguments) = function_arguments(check, &[function]) {
            return (arguments.len() == 1).then_some(matcher);
        }
    }
    for (function, matcher, kind) in TYPED_MATCHERS {
        if let Some(arguments) = function_arguments(check, &[function]) {
            return matches!(arguments[..], [value] if flow.kind(value) == *kind).then_some(matcher);
        }
    }
    None
}

fn class_exists(class: &Node<'_>, signatures: Option<&Collector>) -> bool {
    if !matches!(
        class,
        Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_)
    ) {
        return false;
    }
    resolved_name(class).is_some_and(|name| {
        let name = name.trim_start_matches('\\');
        nativeclass::exists(name) || signatures.is_some_and(|signatures| signatures.declares(name))
    })
}

/// toBeEmpty() counts a Countable object, and expect() warns on an undefined variable, empty() does neither.
fn is_empty_matchable(value: &Node<'_>, flow: &TypeMap) -> bool {
    let is_no_object = flow.get_defined(value).is_some_and(|known| {
        !known.is_never()
            && !known
                .atoms()
                .iter()
                .any(|atom| atom.is_object() || matches!(atom, Atom::Iterable(_) | Atom::Callable))
    });
    is_no_object
        && matches!(
            value,
            Node::ExprVariable(_)
                | Node::ExprFunctionCall(_)
                | Node::ExprMethodCall(_)
                | Node::ExprStaticCall(_)
                | Node::ExprNullsafeMethodCall(_)
        )
}

fn class_constant<'a>(arena: &'a Arena, class: Node<'a>) -> Node<'a> {
    ExprClassConstFetch {
        class: Some(class),
        double_colon_tkn: Some(tokens::token(arena, TokenId::T_PAAMAYIM_NEKUDOTAYIM, "::")),
        r#const: Some(identifier(arena, TokenId::T_CLASS, "class")),
        ..Default::default()
    }
    .node(arena)
}

#[cfg(test)]
mod tests {
    use super::PestExpectTypeCheckToMatcher;
    use rustor_base::testing::assert_rule;

    #[test]
    fn expects_the_type() {
        assert_rule(
            &PestExpectTypeCheckToMatcher::new(),
            "<?php
it('checks types', function () {
    $name = getenv('NAME');
    $items = ['a'];

    expect(is_string($name))->toBeTrue();
    expect(is_int($name))->toBeFalse('not an int');
    expect(is_null($name))->toBeFalse();
    expect($name instanceof DateTime)->toBeTrue();
    expect(empty($items))->toBeFalse();
    expect(empty(array_filter($items)))->toBeTrue();
    expect(is_dir('/tmp'))->toBeTrue();
    expect(file_exists('/tmp/file'))->toBeFalse();
    expect(is_nan(sqrt(-1.0)))->toBeTrue();
    expect(is_array($items))->toBeTrue()->and(is_float(1.5))->toBeTrue();
});",
            "<?php
it('checks types', function () {
    $name = getenv('NAME');
    $items = ['a'];

    expect($name)->toBeString();
    expect($name)->not->toBeInt('not an int');
    expect($name)->not->toBeNull();
    expect($name)->toBeInstanceOf(DateTime::class);
    expect($items)->not->toBeEmpty();
    expect(array_filter($items))->toBeEmpty();
    expect('/tmp')->toBeDirectory();
    expect('/tmp/file')->not->toBeFile();
    expect(sqrt(-1.0))->toBeNan();
    expect($items)->toBeArray()->and(1.5)->toBeFloat();
});",
        );
    }

    #[test]
    fn leaves_checks_a_matcher_reads_differently_untouched() {
        let source = "<?php
it('keeps checks', function (int $count, Countable $collection, string $word) {
    if ($count > 1) {
        $plural = 's';
    }
    $handle = fopen('php://memory', 'r');
    expect(is_resource($handle))->toBeTrue();
    expect($handle instanceof MissingClass)->toBeFalse();
    expect(empty($collection))->toBeFalse();
    expect(empty($undefined))->toBeTrue();
    expect(empty($_GET['page']))->toBeTrue();
    expect(empty($plural))->toBeTrue();
    $counts = array_count_values(str_split($word));
    expect(empty($counts['b']))->toBeTrue();
    expect(is_nan($count))->toBeFalse();
    expect(is_file($word))->toBeTrue();
    expect(file_exists($collection))->toBeFalse();
    expect(is_callable($handle, true))->toBeFalse();
});";
        assert_rule(&PestExpectTypeCheckToMatcher::new(), source, source);
    }

    #[test]
    fn leaves_other_matchers_untouched() {
        let source = "<?php
expect(is_string($name))->not->toBeTrue();
expect(is_string($name))->toBeTrue()->toBeBool();
expect(is_string($name))->toBe(true);";
        assert_rule(&PestExpectTypeCheckToMatcher::new(), source, source);
    }
}
