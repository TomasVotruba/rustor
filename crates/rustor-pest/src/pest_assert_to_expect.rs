//! Changes the PHPUnit asserts of a Pest test to expect(), where a matcher
//! passes on the same values - port of Rector's AssertToExpectRector.

use std::sync::Arc;

use php_parser::ast::{Arena, Argument, Node};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::{positional_arguments, string_value};
use rustor_base::rule::internal::flow::{Kind, TypeMap};
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::pest::is_comparable;
use rustor_base::rule::internal::snippet::{parse_expression, print, replacement};

/// Asserts of a value alone.
const MATCHER_BY_VALUE_ASSERT: &[(&str, &str)] = &[
    ("assertEmpty", "toBeEmpty"),
    ("assertFalse", "toBeFalse"),
    ("assertInfinite", "toBeInfinite"),
    ("assertIsArray", "toBeArray"),
    ("assertIsBool", "toBeBool"),
    ("assertIsCallable", "toBeCallable"),
    ("assertIsFloat", "toBeFloat"),
    ("assertIsInt", "toBeInt"),
    ("assertIsIterable", "toBeIterable"),
    ("assertIsList", "toBeList"),
    ("assertIsNumeric", "toBeNumeric"),
    ("assertIsObject", "toBeObject"),
    ("assertIsResource", "toBeResource"),
    ("assertIsScalar", "toBeScalar"),
    ("assertIsString", "toBeString"),
    ("assertNan", "toBeNan"),
    ("assertNull", "toBeNull"),
    ("assertTrue", "toBeTrue"),
];

/// Asserts of an expected value, then the actual one.
const MATCHER_BY_EXPECTED_ASSERT: &[(&str, &str)] = &[
    ("assertContainsOnlyInstancesOf", "toContainOnlyInstancesOf"),
    ("assertCount", "toHaveCount"),
    ("assertEquals", "toEqual"),
    ("assertEqualsCanonicalizing", "toEqualCanonicalizing"),
    ("assertInstanceOf", "toBeInstanceOf"),
    ("assertSame", "toBe"),
    ("assertSameSize", "toHaveSameSize"),
];

/// Their matchers take a number or a date to compare with.
const MATCHER_BY_COMPARISON_ASSERT: &[(&str, &str)] = &[
    ("assertGreaterThan", "toBeGreaterThan"),
    ("assertGreaterThanOrEqual", "toBeGreaterThanOrEqual"),
    ("assertLessThan", "toBeLessThan"),
    ("assertLessThanOrEqual", "toBeLessThanOrEqual"),
];

/// The matchers reject other values than a string, where the asserts cast e.g. a Stringable object.
const MATCHER_BY_STRING_VALUE_ASSERT: &[(&str, &str)] = &[
    ("assertDirectoryExists", "toBeDirectory"),
    ("assertFileExists", "toBeFile"),
    ("assertJson", "toBeJson"),
];

/// Like [`MATCHER_BY_STRING_VALUE_ASSERT`], with an expected value first.
const MATCHER_BY_STRING_EXPECTED_ASSERT: &[(&str, &str)] = &[
    ("assertMatchesRegularExpression", "toMatch"),
    ("assertStringContainsString", "toContain"),
    ("assertStringEndsWith", "toEndWith"),
    ("assertStringStartsWith", "toStartWith"),
];

/// The assert each negated one is the opposite of.
const ASSERT_BY_NEGATED_ASSERT: &[(&str, &str)] = &[
    ("assertArrayNotHasKey", "assertArrayHasKey"),
    ("assertDirectoryDoesNotExist", "assertDirectoryExists"),
    ("assertDoesNotMatchRegularExpression", "assertMatchesRegularExpression"),
    ("assertFileDoesNotExist", "assertFileExists"),
    ("assertIsNotArray", "assertIsArray"),
    ("assertIsNotBool", "assertIsBool"),
    ("assertIsNotCallable", "assertIsCallable"),
    ("assertIsNotFloat", "assertIsFloat"),
    ("assertIsNotInt", "assertIsInt"),
    ("assertIsNotIterable", "assertIsIterable"),
    ("assertIsNotNumeric", "assertIsNumeric"),
    ("assertIsNotObject", "assertIsObject"),
    ("assertIsNotResource", "assertIsResource"),
    ("assertIsNotScalar", "assertIsScalar"),
    ("assertIsNotString", "assertIsString"),
    ("assertNotContains", "assertContains"),
    ("assertNotContainsEquals", "assertContainsEquals"),
    ("assertNotCount", "assertCount"),
    ("assertNotEmpty", "assertEmpty"),
    ("assertNotEquals", "assertEquals"),
    ("assertNotEqualsCanonicalizing", "assertEqualsCanonicalizing"),
    ("assertNotEqualsWithDelta", "assertEqualsWithDelta"),
    ("assertNotFalse", "assertFalse"),
    ("assertNotInstanceOf", "assertInstanceOf"),
    ("assertNotNull", "assertNull"),
    ("assertNotSame", "assertSame"),
    ("assertNotSameSize", "assertSameSize"),
    ("assertNotTrue", "assertTrue"),
    ("assertObjectNotHasProperty", "assertObjectHasProperty"),
    ("assertStringEndsNotWith", "assertStringEndsWith"),
    ("assertStringNotContainsString", "assertStringContainsString"),
    ("assertStringStartsNotWith", "assertStringStartsWith"),
];

/// The matchers take other arguments in place of the message.
const MATCHERS_WITHOUT_MESSAGE: &[&str] = &["toContain", "toContainEqual", "toHaveKey", "toHaveProperty"];

/// Turns `$this->assertSame(10, $total)` into `expect($total)->toBe(10)`.
#[derive(Default)]
pub struct PestAssertToExpect {
    signatures: Option<Arc<Collector>>,
    registry: Option<Arc<Registry>>,
}

impl PestAssertToExpect {
    pub fn new() -> Self {
        Self::default()
    }

    /// Also types the calls and dates by the collected classes and functions.
    pub fn with_project(signatures: Arc<Collector>, registry: Arc<Registry>) -> Self {
        PestAssertToExpect {
            signatures: Some(signatures),
            registry: Some(registry),
        }
    }
}

impl Rule for PestAssertToExpect {
    fn name(&self) -> &'static str {
        "pest-assert-to-expect"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let flow = context.types(root, self.signatures.as_deref());
        let empty = Registry::new();
        let registry = self.registry.as_deref().unwrap_or(&empty);
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            match node {
                // a test class keeps its asserts
                Node::StmtClass(_) | Node::StmtTrait(_) | Node::StmtEnum(_) | Node::StmtInterface(_) => return false,
                Node::StmtExpression(statement) => {
                    if let Some(expr) = statement.expr.as_mut()
                        && let Some(expect) = expect_of(context.arena, expr, &flow, registry)
                    {
                        *expr = replacement(context.arena, expect, expr);
                        changed = true;
                    }
                }
                _ => {}
            }
            true
        });
        changed
    }
}

fn expect_of<'a>(arena: &'a Arena, assert: &Node<'a>, flow: &TypeMap, registry: &Registry) -> Option<Node<'a>> {
    let (name, arguments) = phpunit_assert(assert)?;
    let arguments = positional_arguments(arguments)?;
    let positive = lookup(ASSERT_BY_NEGATED_ASSERT, name);
    let not = if positive.is_some() { "->not" } else { "" };
    let (value, matcher, rest) = matcher_of(positive.unwrap_or(name), &arguments, flow, registry)?;
    if MATCHERS_WITHOUT_MESSAGE.contains(&matcher) && rest.len() > 1 {
        return None;
    }
    let rest: Vec<String> = rest.into_iter().map(print).collect();
    parse_expression(
        arena,
        &format!("expect({}){not}->{matcher}({})", print(value), rest.join(", ")),
    )
}

/// The name and arguments of a call on `$this` or on the PHPUnit Assert class.
fn phpunit_assert<'t, 'a>(node: &'t Node<'a>) -> Option<(&'t str, &'t [Node<'a>])> {
    match node {
        Node::ExprMethodCall(call) => {
            let Node::ExprVariable(variable) = call.var.as_ref()? else {
                return None;
            };
            let Some(Node::Identifier(name)) = variable.name.as_ref() else {
                return None;
            };
            (text(name.value).trim_start_matches('$') == "this")
                .then_some((identifier_name(call.method.as_ref())?, call.args.as_deref()?))
        }
        Node::ExprStaticCall(call) => resolved_name(call.class.as_ref()?)?
            .trim_start_matches('\\')
            .eq_ignore_ascii_case("PHPUnit\\Framework\\Assert")
            .then_some((identifier_name(call.call.as_ref())?, call.args.as_deref()?)),
        _ => None,
    }
}

type Match<'t, 'a> = (&'t Node<'a>, &'static str, Vec<&'t Node<'a>>);

/// The value to expect, its matcher and the arguments of the matcher.
fn matcher_of<'t, 'a>(
    assert: &str,
    arguments: &[&'t Argument<'a>],
    flow: &TypeMap,
    registry: &Registry,
) -> Option<Match<'t, 'a>> {
    let arguments: Vec<&'t Node<'a>> = arguments
        .iter()
        .map(|argument| argument.expr.as_ref())
        .collect::<Option<_>>()?;
    let (first, rest) = arguments.split_first()?;
    if rest.len() < 2 {
        let matcher = lookup(MATCHER_BY_VALUE_ASSERT, assert)
            .or_else(|| lookup(MATCHER_BY_STRING_VALUE_ASSERT, assert).filter(|_| flow.kind(first) == Kind::String));
        if let Some(matcher) = matcher {
            return Some((first, matcher, rest.to_vec()));
        }
    }
    let (actual, rest) = rest.split_first()?;
    let matcher = if assert == "assertEqualsWithDelta" {
        if rest.is_empty() {
            return None;
        }
        "toEqualWithDelta"
    } else if rest.len() > 1 {
        return None;
    } else {
        lookup(MATCHER_BY_EXPECTED_ASSERT, assert).or_else(|| typed_matcher(assert, first, actual, flow, registry))?
    };
    let expected = std::iter::once(*first).chain(rest.iter().copied()).collect();
    Some((actual, matcher, expected))
}

/// The matchers that pass on the same values as the assert only for some types.
fn typed_matcher(
    assert: &str,
    expected: &Node<'_>,
    actual: &Node<'_>,
    flow: &TypeMap,
    registry: &Registry,
) -> Option<&'static str> {
    if let Some(matcher) = lookup(MATCHER_BY_COMPARISON_ASSERT, assert) {
        return is_comparable(expected, flow, registry).then_some(matcher);
    }
    if let Some(matcher) = lookup(MATCHER_BY_STRING_EXPECTED_ASSERT, assert) {
        return (flow.kind(actual) == Kind::String).then_some(matcher);
    }
    match assert {
        "assertContains" => Some("toContain"),
        "assertContainsEquals" => Some("toContainEqual"),
        "assertObjectHasProperty" => Some("toHaveProperty"),
        // toHaveKey() turns an object to an array
        "assertArrayHasKey" => {
            (flow.kind(actual) == Kind::Array && is_plain_key(expected, flow)).then_some("toHaveKey")
        }
        _ => None,
    }
}

/// toHaveKey() reads "a.b" as the key "b" in the array of key "a".
fn is_plain_key(key: &Node<'_>, flow: &TypeMap) -> bool {
    match string_value(key) {
        Some(value) => !value.contains(&b'.'),
        None => flow.kind(key) == Kind::Int,
    }
}

fn lookup(table: &[(&str, &'static str)], name: &str) -> Option<&'static str> {
    table
        .iter()
        .find(|(assert, _)| *assert == name)
        .map(|(_, found)| *found)
}

#[cfg(test)]
mod tests {
    use super::PestAssertToExpect;
    use rustor_base::testing::assert_rule;

    #[test]
    fn expects_with_the_matcher() {
        assert_rule(
            &PestAssertToExpect::new(),
            "<?php

use PHPUnit\\Framework\\Assert;

it('asserts', function (int $total, array $items, string $title, float $price, $unknown) {
    $this->assertSame(10, $total);
    $this->assertNotSame(10, $total, 'not ten');
    $this->assertEquals([1, 2], $items);
    $this->assertTrue($total > 5);
    // with a comment
    $this->assertNotNull($unknown);
    $this->assertCount(2, $items, 'two items');
    $this->assertInstanceOf(DateTime::class, $unknown);
    $this->assertIsNotString($unknown);
    $this->assertGreaterThan(5, $total);
    $this->assertEqualsWithDelta(9.99, $price, 0.01, 'close');
    $this->assertContains('a', $items);
    $this->assertNotContainsEquals('a', $items);
    $this->assertStringContainsString('Pest', $title);
    $this->assertStringStartsNotWith('Pest', $title, 'no prefix');
    $this->assertArrayHasKey('id', $items);
    $this->assertFileDoesNotExist('/tmp/' . $title);
    Assert::assertEmpty($items);
});",
            "<?php

use PHPUnit\\Framework\\Assert;

it('asserts', function (int $total, array $items, string $title, float $price, $unknown) {
    expect($total)->toBe(10);
    expect($total)->not->toBe(10, 'not ten');
    expect($items)->toEqual([1, 2]);
    expect($total > 5)->toBeTrue();
    // with a comment
    expect($unknown)->not->toBeNull();
    expect($items)->toHaveCount(2, 'two items');
    expect($unknown)->toBeInstanceOf(DateTime::class);
    expect($unknown)->not->toBeString();
    expect($total)->toBeGreaterThan(5);
    expect($price)->toEqualWithDelta(9.99, 0.01, 'close');
    expect($items)->toContain('a');
    expect($items)->not->toContainEqual('a');
    expect($title)->toContain('Pest');
    expect($title)->not->toStartWith('Pest', 'no prefix');
    expect($items)->toHaveKey('id');
    expect('/tmp/' . $title)->not->toBeFile();
    expect($items)->toBeEmpty();
});",
        );
    }

    #[test]
    fn leaves_asserts_a_matcher_reads_differently_untouched() {
        let source = "<?php

it('keeps asserts a matcher reads differently', function (array $items, string $title, Stringable $path, ArrayAccess $map, $unknown) {
    // the matchers reject other values than a string
    $this->assertStringContainsString('Pest', $path);
    $this->assertFileExists($unknown);
    // the message would be one more needle or the value of the key
    $this->assertContains('a', $items, 'has a');
    $this->assertStringContainsString('Pest', $title, 'mentions Pest');
    $this->assertArrayHasKey('id', $items, 'has id');
    // toHaveKey() reads \"a.b\" as a nested key, and turns an object to an array
    $this->assertArrayHasKey('address.city', $items);
    $this->assertArrayHasKey('id', $map);
    // the comparison matchers take a number or a date
    $this->assertGreaterThan($unknown, 5);
    $this->assertSame(...$items);
    $this->assertSame(expected: 1, actual: $unknown);
});";
        assert_rule(&PestAssertToExpect::new(), source, source);
    }

    #[test]
    fn leaves_asserts_without_a_matcher_untouched() {
        let source = "<?php

it('keeps asserts without a matcher', function ($response) {
    $this->assertDatabaseHas('users', ['id' => 1]);
    $this->assertFileEquals('a.txt', 'b.txt');
    $response->assertSame(1, 1);
    $this->markTestSkipped();
});";
        assert_rule(&PestAssertToExpect::new(), source, source);
    }

    #[test]
    fn leaves_a_test_class_untouched() {
        let source = "<?php

use PHPUnit\\Framework\\Assert;
use PHPUnit\\Framework\\TestCase;

final class SomeTest extends TestCase
{
    public function test(): void
    {
        $this->assertSame(1, 1);
        Assert::assertTrue(true);

        array_map(function (int $item): void {
            $this->assertSame(1, $item);
        }, [1]);
    }
}";
        assert_rule(&PestAssertToExpect::new(), source, source);
    }
}
