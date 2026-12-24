//! Turns PHPUnit's removed `@expectedException*` method annotations into
//! `$this->expectException*()` calls opening the test - port of Rector's
//! ExceptionAnnotationRector. An exception class known to exist becomes
//! `\Foo::class`, any other a string, as Rector does.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Arena, Node, StmtClassMethod, Vec};
use php_parser::version::Version;
use php_parser::{Config, parse};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::{method_leading_token_mut, remove_tags};
use rustor_base::rule::internal::docclass::{self, Imports};
use rustor_base::rule::internal::doctrineannotation::{self, single_quoted};
use rustor_base::rule::internal::nodewalk::{indentation, set_leading_trivia};
use rustor_base::rule::internal::phpunit::TestClasses;
use rustor_base::rule::internal::tokens;

/// Each tag with its method, in the order the calls open the test.
const ANNOTATIONS: [(&str, &str); 4] = [
    ("expectedException", "expectException"),
    ("expectedExceptionCode", "expectExceptionCode"),
    ("expectedExceptionMessage", "expectExceptionMessage"),
    ("expectedExceptionMessageRegExp", "expectExceptionMessageRegExp"),
];

/// Replaces the exception annotations with expectException*() calls.
#[derive(Default)]
pub struct ExceptionAnnotationToExpectException {
    class_registry: Option<Arc<Registry>>,
}

impl ExceptionAnnotationToExpectException {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for ExceptionAnnotationToExpectException {
    fn name(&self) -> &'static str {
        "exception-annotation-to-expect-exception"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let imports = docclass::collect(root);
        let mut changed = false;
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        test_classes.each_mut(root, &mut |class| {
            let Node::StmtClass(class) = class else {
                return;
            };
            for statement in class.stmts.iter_mut().flatten() {
                changed |= refactor(context.arena, statement, &imports);
            }
        });
        changed
    }
}

/// Whether it changed the node.
fn refactor<'a>(arena: &'a Arena, node: &mut Node<'a>, imports: &Imports) -> bool {
    let Some((_, comment)) = doctrineannotation::doc_comment(node) else {
        return false;
    };
    let indent = indentation(node) + "    ";
    let Node::StmtClassMethod(method) = node else {
        return false;
    };
    if !matches!(method.stmt, Some(Node::StmtStmtList(_))) {
        return false;
    }
    let Some(doc) = doctrineannotation::parse(comment) else {
        return false;
    };

    let tags = doc.tags();
    let mut calls = std::vec::Vec::new();
    let mut converted = HashSet::new();
    for (tag_name, method_name) in ANNOTATIONS {
        for tag in tags.iter().filter(|tag| tag.name == tag_name) {
            let Some(argument) = argument(tag_name, &tag.description, imports) else {
                return false;
            };
            calls.push(format!("$this->{method_name}({argument});"));
            converted.insert(format!("@{tag_name}"));
        }
    }
    if calls.is_empty() {
        return false;
    }
    let Some(mut statements) = parse_statements(arena, &calls.join("\n")) else {
        return false;
    };

    if !remove_tags(arena, method_leading_token_mut(method), |tag| {
        converted.contains(&tag.name)
    }) {
        return false;
    }
    prepend(arena, method, &mut statements, indent);
    true
}

/// Puts the statements, each on its own line, ahead of the method body.
fn prepend<'a>(arena: &'a Arena, method: &mut StmtClassMethod<'a>, statements: &mut Vec<'a, Node<'a>>, indent: String) {
    let Some(Node::StmtStmtList(body)) = &mut method.stmt else {
        return;
    };
    let indent = match body.stmts.as_deref().unwrap_or_default().first() {
        Some(first) => indentation(first),
        None => indent,
    };
    for statement in statements.iter_mut() {
        set_leading_trivia(arena, statement, tokens::whitespace(arena, &format!("\n{indent}")));
    }
    statements.extend(body.stmts.take().into_iter().flatten());
    body.stmts = Some(std::mem::replace(statements, Vec::new_in(arena)));
}

/// Prints the tag value as Rector's PhpDocValueToNodeMapper does: the message as
/// a string, `Foo::BAR` as a constant fetch, a known class as `\Foo::class`,
/// anything else as a string.
fn argument(tag: &str, value: &str, imports: &Imports) -> Option<String> {
    if value.is_empty() || value.contains('\n') {
        return None;
    }
    if tag == "expectedExceptionMessage" {
        return Some(single_quoted(value));
    }
    if let Some((class, constant)) = value.split_once("::") {
        return (is_class_name(class) && is_identifier(constant)).then(|| value.to_string());
    }
    // Rector trims the leading backslash, which would change a regular expression
    if tag == "expectedExceptionMessageRegExp" && value.starts_with('\\') {
        return None;
    }
    let reference = value.trim_start_matches('\\');
    if tag != "expectedExceptionMessageRegExp" && is_class_name(reference) && imports.known(reference, None) {
        return Some(format!("\\{reference}::class"));
    }
    Some(single_quoted(reference))
}

/// Matches `\?Name(\Name)*`.
fn is_class_name(value: &str) -> bool {
    value.strip_prefix('\\').unwrap_or(value).split('\\').all(is_identifier)
}

fn is_identifier(value: &str) -> bool {
    let mut bytes = value.bytes();
    bytes
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

fn parse_statements<'a>(arena: &'a Arena, code: &str) -> Option<Vec<'a, Node<'a>>> {
    let source = arena.alloc_str(&format!("<?php\n{code}"));
    let config = Config {
        version: Some(Version::new(8, 4)),
    };
    let parsed = parse(arena, source.as_bytes(), config).ok()?;
    if !parsed.errors.is_empty() {
        return None;
    }
    match parsed.root {
        Some(Node::Root(root)) => root.stmts.take(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::ExceptionAnnotationToExpectException;
    use rustor_base::testing::assert_rule;

    #[test]
    fn constant_code() {
        assert_rule(
            &ExceptionAnnotationToExpectException::default(),
            r#"<?php

use PHPUnit\Framework\TestCase;
use Rector\PHPUnit\Tests\PHPUnit60\Rector\ClassMethod\ExceptionAnnotationRector\Source\SomeConstant;

final class ConstantCode extends TestCase
{
    /**
     * @expectedExceptionCode SomeConstant::ERROR_CODE
     */
    public function testThrowExceptionWhenOperatorIsInvalid(): void
    {
    }
}"#,
            r#"<?php

use PHPUnit\Framework\TestCase;
use Rector\PHPUnit\Tests\PHPUnit60\Rector\ClassMethod\ExceptionAnnotationRector\Source\SomeConstant;

final class ConstantCode extends TestCase
{
    public function testThrowExceptionWhenOperatorIsInvalid(): void
    {
        $this->expectExceptionCode(SomeConstant::ERROR_CODE);
    }
}"#,
        );
    }

    #[test]
    fn fixture2() {
        assert_rule(
            &ExceptionAnnotationToExpectException::default(),
            r#"<?php

final class MyTest2 extends \PHPUnit_Framework_TestCase
{
    /**
     * @expectedException \Phpml\Exception\InvalidArgumentException
     * @expectedExceptionMessage Invalid operator "~=" provided
     */
    public function testThrowExceptionWhenOperatorIsInvalid(): void
    {
        Comparison::compare(1, 1, '~=');

        // extra line
    }
}"#,
            r#"<?php

final class MyTest2 extends \PHPUnit_Framework_TestCase
{
    public function testThrowExceptionWhenOperatorIsInvalid(): void
    {
        $this->expectException('Phpml\Exception\InvalidArgumentException');
        $this->expectExceptionMessage('Invalid operator "~=" provided');
        Comparison::compare(1, 1, '~=');

        // extra line
    }
}"#,
        );
    }

    #[test]
    fn fixture3() {
        assert_rule(
            &ExceptionAnnotationToExpectException::default(),
            r#"<?php

final class MyTest3 extends \PHPUnit_Framework_TestCase
{
    /**
     * @expectedException \Exception
     */
    public function testThrowExceptionWhenOperatorIsInvalid(): void
    {
    }
}"#,
            r#"<?php

final class MyTest3 extends \PHPUnit_Framework_TestCase
{
    public function testThrowExceptionWhenOperatorIsInvalid(): void
    {
        $this->expectException(\Exception::class);
    }
}"#,
        );
    }

    #[test]
    fn fixture4() {
        assert_rule(
            &ExceptionAnnotationToExpectException::default(),
            r#"<?php
/*
 * This file is part of PHPUnit.
 *
 * (c) Sebastian Bergmann <sebastian@phpunit.de>
 *
 * For the full copyright and license information, please view the LICENSE
 * file that was distributed with this source code.
 */
use PHPUnit\Framework\TestCase;

class ExceptionMessageTest extends TestCase
{
    /**
     * @expectedException \Exception
     */
    public function testLiteralMessage(): void
    {
        throw new \Exception('A literal exception message');
    }

    /**
     * @expectedException \Exception
     */
    public function testPartialMessageBegin(): void
    {
        throw new \Exception('A partial exception message');
    }
}"#,
            r#"<?php
/*
 * This file is part of PHPUnit.
 *
 * (c) Sebastian Bergmann <sebastian@phpunit.de>
 *
 * For the full copyright and license information, please view the LICENSE
 * file that was distributed with this source code.
 */
use PHPUnit\Framework\TestCase;

class ExceptionMessageTest extends TestCase
{
    public function testLiteralMessage(): void
    {
        $this->expectException(\Exception::class);
        throw new \Exception('A literal exception message');
    }

    public function testPartialMessageBegin(): void
    {
        $this->expectException(\Exception::class);
        throw new \Exception('A partial exception message');
    }
}"#,
        );
    }

    #[test]
    fn fixture5() {
        assert_rule(
            &ExceptionAnnotationToExpectException::default(),
            r#"<?php

use PHPUnit\Framework\TestCase;

class Fixture5Test extends TestCase
{
    /**
     * @expectedException \Exception
     * @expectedExceptionMessage Message referencing a method, SomeClass::someMethod
     */
    public function testLiteralMessage(): void
    {
        throw new \Exception('Message referencing a method, SomeClass::someMethod');
    }
}"#,
            r#"<?php

use PHPUnit\Framework\TestCase;

class Fixture5Test extends TestCase
{
    public function testLiteralMessage(): void
    {
        $this->expectException(\Exception::class);
        $this->expectExceptionMessage('Message referencing a method, SomeClass::someMethod');
        throw new \Exception('Message referencing a method, SomeClass::someMethod');
    }
}"#,
        );
    }

    #[test]
    fn fixture6() {
        assert_rule(
            &ExceptionAnnotationToExpectException::default(),
            r#"<?php

use PHPUnit\Framework\TestCase;

class Fixture6Test extends TestCase
{
    /**
     * @expectedException \Exception
     * @expectedExceptionMessage SomeClass::someMethod
     */
    public function testLiteralMessage(): void
    {
        throw new \Exception('Message referencing a method, SomeClass::someMethod');
    }
}"#,
            r#"<?php

use PHPUnit\Framework\TestCase;

class Fixture6Test extends TestCase
{
    public function testLiteralMessage(): void
    {
        $this->expectException(\Exception::class);
        $this->expectExceptionMessage('SomeClass::someMethod');
        throw new \Exception('Message referencing a method, SomeClass::someMethod');
    }
}"#,
        );
    }

    #[test]
    fn fixture() {
        assert_rule(
            &ExceptionAnnotationToExpectException::default(),
            r#"<?php

final class MyTest extends \PHPUnit_Framework_TestCase
{
    /**
     * @expectedException \FooException
     */
    public function test()
    {
        // some code

    }
}"#,
            r#"<?php

final class MyTest extends \PHPUnit_Framework_TestCase
{
    public function test()
    {
        $this->expectException('FooException');
        // some code

    }
}"#,
        );
    }

    #[test]
    fn skip_method_with_null_php_doc() {
        assert_rule(
            &ExceptionAnnotationToExpectException::default(),
            r#"<?php

use PHPUnit\Framework\TestCase;

class SkipMethodWithNullPhpDoc extends TestCase
{
    public function testLiteralMessage(): void
    {
        $this->expectException('Exception');
        throw new \Exception('A literal exception message');
    }

    // test

    public function testPartialMessageBegin(): void
    {
        throw new \Exception('A partial exception message');
    }
}"#,
            r#"<?php

use PHPUnit\Framework\TestCase;

class SkipMethodWithNullPhpDoc extends TestCase
{
    public function testLiteralMessage(): void
    {
        $this->expectException('Exception');
        throw new \Exception('A literal exception message');
    }

    // test

    public function testPartialMessageBegin(): void
    {
        throw new \Exception('A partial exception message');
    }
}"#,
        );
    }

    #[test]
    fn skip_outside_a_test_case() {
        assert_rule(
            &ExceptionAnnotationToExpectException::default(),
            r#"<?php

final class SomeService
{
    /**
     * @expectedException \Exception
     */
    public function run()
    {
    }
}"#,
            r#"<?php

final class SomeService
{
    /**
     * @expectedException \Exception
     */
    public function run()
    {
    }
}"#,
        );
    }
}
