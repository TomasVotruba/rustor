//! Turns `$this->assertSame(1, preg_match($pattern, $string), $message)` into
//! `$this->assertMatchesRegularExpression($pattern, $string, $message)`.
//!
//! The expected value must be the literal 0 or 1, or - for the loose
//! assertEquals()/assertNotEquals() - true or false. preg_match() may pass a
//! third, matches argument only when nothing else in the method reads it, and
//! nothing past it, since an offset changes the match.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Arena, ExprFunctionCall, Node};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{inspect, leading_token, set_leading_trivia};
use rustor_base::rule::internal::phpunit::{
    TestClasses, call_name, call_of, call_positional_arguments, is_test_case_call, rename_call,
};
use rustor_base::rule::internal::tokens;

/// Each comparison with whether it asserts a match when the expected value
/// is 1.
const EXPECTS_MATCH: [(&str, bool); 4] = [
    ("assertSame", true),
    ("assertEquals", true),
    ("assertNotSame", false),
    ("assertNotEquals", false),
];

/// Replaces preg_match() comparisons with the regular expression assertions.
#[derive(Default)]
pub struct AssertRegexp {
    class_registry: Option<Arc<Registry>>,
}

impl AssertRegexp {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for AssertRegexp {
    fn name(&self) -> &'static str {
        "assert-regexp"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        test_classes.inspect_scoped(root, false, &mut |node, in_test_case| {
            if !matches!(node, Node::StmtClassMethod(_)) {
                return true;
            }
            let variable_counts = count_variables(node);
            let Node::StmtClassMethod(method) = node else {
                return false;
            };
            let Some(body) = &mut method.stmt else {
                return false;
            };
            test_classes.inspect_scoped(body, in_test_case, &mut |child, child_in_test_case| {
                if let Node::StmtExpression(statement) = child
                    && let Some(call) = &mut statement.expr
                    && is_test_case_call(call, child_in_test_case)
                {
                    changed |= refactor(arena, call, &variable_counts);
                }
                true
            });
            false
        });
        changed
    }
}

/// Whether the call changed.
fn refactor<'a>(arena: &'a Arena, call: &mut Node<'a>, variable_counts: &HashMap<String, usize>) -> bool {
    let Some(name) = call_name(call) else {
        return false;
    };
    let Some((_, asserts_match)) = EXPECTS_MATCH
        .iter()
        .find(|(comparison, _)| name.eq_ignore_ascii_case(comparison))
    else {
        return false;
    };
    let Some(arguments) = call_positional_arguments(call) else {
        return false;
    };
    if arguments.len() < 2 {
        return false;
    }
    let Some(Node::ExprFunctionCall(preg_match)) = &arguments[1].expr else {
        return false;
    };
    if !funccall::single_name_part(preg_match.function.as_ref())
        .is_some_and(|part| text(part.value).eq_ignore_ascii_case("preg_match"))
    {
        return false;
    }
    if !has_movable_arguments(preg_match, variable_counts) {
        return false;
    }
    let loose = name.to_ascii_lowercase().contains("equals");
    let Some(expected) = arguments[0].expr.as_ref().and_then(|expr| expected_value(expr, loose)) else {
        return false;
    };

    let new_name = if expected == *asserts_match {
        "assertMatchesRegularExpression"
    } else {
        "assertDoesNotMatchRegularExpression"
    };
    rename_call(arena, call, new_name);

    let Some(parts) = call_of(call) else {
        return true;
    };
    let Some(assert_arguments) = parts.args else {
        return true;
    };
    let Some(Node::Argument(second)) = assert_arguments.get_mut(1) else {
        return true;
    };
    let Some(Node::ExprFunctionCall(preg_match)) = &mut second.expr else {
        return true;
    };
    let Some(preg_arguments) = preg_match.args.take() else {
        return true;
    };
    for (index, mut preg_argument) in preg_arguments.into_iter().take(2).enumerate() {
        if let Node::Argument(argument) = &mut preg_argument
            && let Some(Node::Identifier(identifier)) = &mut argument.name
            && text(identifier.value) == "subject"
        {
            identifier.value = Some(b"string");
            if let Some(token) = identifier.identifier_tkn {
                identifier.identifier_tkn = Some(tokens::with_value(arena, token, "string"));
            }
        }
        if let Some(old_leading) = leading_token(&assert_arguments[index]) {
            set_leading_trivia(arena, &mut preg_argument, old_leading.free_floating);
        }
        assert_arguments[index] = preg_argument;
    }
    true
}

/// Whether the pattern and subject arguments of a preg_match() call can move
/// onto the assertion: positional or named by their own names, with no
/// unpacking, and at most an unused matches variable after them.
fn has_movable_arguments(preg_match: &ExprFunctionCall<'_>, variable_counts: &HashMap<String, usize>) -> bool {
    let preg_arguments = preg_match.args.as_deref().unwrap_or_default();
    if preg_arguments.len() < 2 || preg_arguments.len() > 3 {
        return false;
    }
    let mut arguments = Vec::with_capacity(preg_arguments.len());
    for argument in preg_arguments {
        let Node::Argument(argument) = argument else {
            return false;
        };
        if argument.variadic_tkn.is_some() || argument.expr.is_none() {
            return false;
        }
        arguments.push(argument);
    }
    for (index, argument) in arguments.iter().enumerate() {
        if argument.name.is_none() {
            continue;
        }
        let allowed = match identifier_name(argument.name.as_ref()) {
            Some("pattern" | "subject") => index <= 1,
            Some("matches") => index == 2,
            _ => false,
        };
        if !allowed {
            return false;
        }
    }
    match arguments.get(2) {
        // a variable the method mentions only once
        Some(matches) => matches
            .expr
            .as_ref()
            .and_then(variable_name)
            .is_some_and(|name| variable_counts.get(name) == Some(&1)),
        None => true,
    }
}

/// How often the method mentions each variable.
fn count_variables(method: &Node<'_>) -> HashMap<String, usize> {
    let mut counts = HashMap::new();
    inspect(method, &mut |node| {
        if let Some(name) = variable_name(node) {
            *counts.entry(name.to_string()).or_insert(0) += 1;
        }
        true
    });
    counts
}

fn variable_name<'a>(expr: &Node<'a>) -> Option<&'a str> {
    match expr {
        Node::ExprVariable(variable) => identifier_name(variable.name.as_ref()),
        _ => None,
    }
}

/// The literal the assertion compares preg_match() to: 1 or 0, or true or
/// false when the comparison is loose.
fn expected_value(expr: &Node<'_>, loose: bool) -> Option<bool> {
    if let Node::ScalarLnumber(number) = expr {
        return match text(number.value) {
            "1" => Some(true),
            "0" => Some(false),
            _ => None,
        };
    }
    if loose && funccall::is_constant(expr, "true") {
        return Some(true);
    }
    if loose && funccall::is_constant(expr, "false") {
        return Some(false);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn turns_comparisons_to_1_and_0_into_regular_expression_assertions() {
        assert_rule(
            &AssertRegexp::default(),
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($string, $message)
    {
        $this->assertSame(1, preg_match('/^a/', $string), $message);
        $this->assertEquals(false, preg_match('/^a/', $string));
        $this->assertNotSame(0, preg_match('/^a/', $string));
    }
}"#,
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($string, $message)
    {
        $this->assertMatchesRegularExpression('/^a/', $string, $message);
        $this->assertDoesNotMatchRegularExpression('/^a/', $string);
        $this->assertMatchesRegularExpression('/^a/', $string);
    }
}"#,
        );
    }

    #[test]
    fn renames_a_named_subject_argument() {
        assert_rule(
            &AssertRegexp::default(),
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($string)
    {
        $this->assertSame(0, preg_match(subject: $string, pattern: '/^a/'));
    }
}"#,
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($string)
    {
        $this->assertDoesNotMatchRegularExpression(string: $string, pattern: '/^a/');
    }
}"#,
        );
    }

    #[test]
    fn drops_an_unused_matches_argument() {
        assert_rule(
            &AssertRegexp::default(),
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($string)
    {
        $this->assertNotEquals(true, preg_match('/^a/', $string, $matches));
    }
}"#,
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($string)
    {
        $this->assertDoesNotMatchRegularExpression('/^a/', $string);
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_matches_argument_read_later_untouched() {
        assert_rule(
            &AssertRegexp::default(),
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($string)
    {
        $this->assertSame(1, preg_match('/^(a)/', $string, $matches));
        $this->assertSame('a', $matches[1]);
    }
}"#,
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($string)
    {
        $this->assertSame(1, preg_match('/^(a)/', $string, $matches));
        $this->assertSame('a', $matches[1]);
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_non_literal_or_strict_boolean_expectation_untouched() {
        assert_rule(
            &AssertRegexp::default(),
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($string, $expected)
    {
        $this->assertSame($expected, preg_match('/^a/', $string));
        $this->assertSame(2, preg_match('/^a/', $string));
        $this->assertSame(false, preg_match('/^a/', $string));
    }
}"#,
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($string, $expected)
    {
        $this->assertSame($expected, preg_match('/^a/', $string));
        $this->assertSame(2, preg_match('/^a/', $string));
        $this->assertSame(false, preg_match('/^a/', $string));
    }
}"#,
        );
    }

    #[test]
    fn leaves_unpacked_and_offset_arguments_untouched() {
        assert_rule(
            &AssertRegexp::default(),
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($string, array $args)
    {
        $this->assertSame(1, preg_match(...$args));
        $this->assertSame(1, preg_match('/^a/', $string, $matches, 0, 3));
    }
}"#,
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($string, array $args)
    {
        $this->assertSame(1, preg_match(...$args));
        $this->assertSame(1, preg_match('/^a/', $string, $matches, 0, 3));
    }
}"#,
        );
    }
}
