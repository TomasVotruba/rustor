//! Turns the `@testWith` docblock tag of a PHPUnit test method into
//! `#[TestWith]` attributes, one per JSON data set line - port of Rector's
//! TestWithAnnotationToAttributeRector. Requires PHP 8.0+.

use std::sync::Arc;

use php_parser::ast::{Arena, Node, StmtClassMethod};
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::{count_tags, doc_comment, method_leading_token};
use rustor_base::rule::internal::doctrineannotation::string_literal;
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier_name};
use rustor_base::rule::internal::nodewalk::{indentation, set_leading_trivia};
use rustor_base::rule::internal::phpunit::{
    DocTags, TestClasses, append_attributes, attribute, has_short_named_attribute, parse_attributes,
};
use rustor_base::rule::internal::tokens;

/// Converts `@testWith` tags to attributes.
pub struct TestWithAnnotationToAttribute {
    pub php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
}

impl TestWithAnnotationToAttribute {
    pub fn new(php_version: Option<Version>) -> Self {
        TestWithAnnotationToAttribute {
            php_version,
            class_registry: None,
        }
    }

    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for TestWithAnnotationToAttribute {
    fn name(&self) -> &'static str {
        "test-with-annotation-to-attribute"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 0)))
        {
            return false;
        }
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let mut changed = false;
        test_classes.each_test_method_mut(root, &mut |node| {
            if matches!(node, Node::StmtClassMethod(method) if is_test_method(method)) {
                changed |= refactor(context.arena, node);
            }
        });
        changed
    }
}

/// Whether the method changed.
fn refactor<'a>(arena: &'a Arena, node: &mut Node<'a>) -> bool {
    let Some(mut doc_tags) = DocTags::read(node) else {
        return false;
    };
    let tags: std::vec::Vec<_> = doc_tags
        .named("testWith")
        .into_iter()
        .chain(doc_tags.named("testwith"))
        .cloned()
        .collect();
    if tags.is_empty() {
        return false;
    }

    let mut texts = std::vec::Vec::new();
    for tag in &tags {
        for line in tag.description.trim().split('\n') {
            let Some(printed) = print_json(line.trim()) else {
                return false;
            };
            texts.push(attribute("TestWith", &[printed]));
        }
        doc_tags.remove(tag);
    }
    let Some(groups) = parse_attributes(arena, &texts) else {
        return false;
    };
    let keyword_indentation = indentation(node);
    let Node::StmtClassMethod(method) = &*node else {
        return false;
    };
    let had_attributes = !method.attr_groups.as_deref().unwrap_or_default().is_empty();
    doc_tags.write(arena, node);
    append_attributes(arena, node, groups);
    // Rector puts the attributes where the docblock was, the method keeping
    // its own line's indentation
    if had_attributes || keyword_indentation.is_empty() {
        return true;
    }
    let Node::StmtClassMethod(method) = node else {
        return true;
    };
    let trivia = tokens::whitespace(arena, &format!("\n{keyword_indentation}"));
    match method
        .modifiers
        .as_deref_mut()
        .and_then(|modifiers| modifiers.first_mut())
    {
        Some(modifier) => set_leading_trivia(arena, modifier, trivia),
        None => {
            if let Some(keyword) = method.function_tkn {
                method.function_tkn = Some(tokens::with_trivia(arena, keyword, trivia));
            }
        }
    }
    true
}

/// Whether PHPUnit runs the method as a test: a public `test*` method, or one
/// marked with `#[Test]` or `@test`.
fn is_test_method(method: &StmtClassMethod<'_>) -> bool {
    if has_modifier(method, "private") || has_modifier(method, "protected") {
        return false;
    }
    if identifier_name(method.name.as_ref()).is_some_and(|name| name.starts_with("test")) {
        return true;
    }
    if has_short_named_attribute(method, "Test") {
        return true;
    }
    doc_comment(method_leading_token(method)).is_some_and(|(_, comment)| count_tags(comment, "@test") > 0)
}

/// Prints a JSON data set as the PHP array Rector's attribute mappers build
/// from the decoded value.
fn print_json(text: &str) -> Option<String> {
    let mut reader = JsonReader {
        bytes: text.as_bytes(),
        position: 0,
    };
    let mut printed = String::new();
    reader.print_value(&mut printed)?;
    reader.skip_whitespace();
    (reader.position == reader.bytes.len()).then_some(printed)
}

/// Reads JSON as Go's json.Decoder does, printing each value as PHP.
struct JsonReader<'s> {
    bytes: &'s [u8],
    position: usize,
}

impl JsonReader<'_> {
    fn skip_whitespace(&mut self) {
        while self
            .bytes
            .get(self.position)
            .is_some_and(|byte| matches!(byte, b' ' | b'\t' | b'\n' | b'\r'))
        {
            self.position += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_whitespace();
        self.bytes.get(self.position).copied()
    }

    fn expect(&mut self, byte: u8) -> Option<()> {
        (self.peek()? == byte).then(|| self.position += 1)
    }

    fn print_value(&mut self, printed: &mut String) -> Option<()> {
        match self.peek()? {
            b'[' => self.print_collection(printed, b']'),
            b'{' => self.print_collection(printed, b'}'),
            b'"' => {
                let value = self.string()?;
                // Rector reads `Foo::BAR` in a string as a constant
                if value.contains("::") {
                    return None;
                }
                printed.push_str(&string_literal(&value, true));
                Some(())
            }
            b't' => self.literal("true", printed),
            b'f' => self.literal("false", printed),
            b'n' => self.literal("null", printed),
            _ => {
                let number = self.number()?;
                printed.push_str(&print_number(number)?);
                Some(())
            }
        }
    }

    fn literal(&mut self, word: &str, printed: &mut String) -> Option<()> {
        let rest = self.bytes.get(self.position..)?;
        if !rest.starts_with(word.as_bytes()) {
            return None;
        }
        self.position += word.len();
        printed.push_str(word);
        Some(())
    }

    fn print_collection(&mut self, printed: &mut String, closing: u8) -> Option<()> {
        self.position += 1;
        printed.push('[');
        let mut first = true;
        while self.peek()? != closing {
            if !first {
                self.expect(b',')?;
                printed.push_str(", ");
            }
            first = false;
            if closing == b'}' {
                if self.peek()? != b'"' {
                    return None;
                }
                let key = self.string()?;
                // PHP turns an integer-like key into an int
                if is_integer(&key) || key.contains("::") {
                    return None;
                }
                self.expect(b':')?;
                printed.push_str(&string_literal(&key, true));
                printed.push_str(" => ");
            }
            self.print_value(printed)?;
        }
        self.position += 1;
        printed.push(']');
        Some(())
    }

    /// Reads a string literal, the reader on its opening quote.
    fn string(&mut self) -> Option<String> {
        self.position += 1;
        let mut value = std::vec::Vec::new();
        loop {
            let byte = *self.bytes.get(self.position)?;
            self.position += 1;
            match byte {
                b'"' => return String::from_utf8(value).ok(),
                b'\\' => {
                    let escaped = *self.bytes.get(self.position)?;
                    self.position += 1;
                    let character = match escaped {
                        b'"' | b'\\' | b'/' => char::from(escaped),
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => self.unicode_escape()?,
                        _ => return None,
                    };
                    value.extend_from_slice(character.encode_utf8(&mut [0; 4]).as_bytes());
                }
                0..0x20 => return None,
                _ => value.push(byte),
            }
        }
    }

    /// Reads the code point of a `\u` escape, joining a surrogate pair; a lone
    /// surrogate turns into U+FFFD as in Go.
    fn unicode_escape(&mut self) -> Option<char> {
        let high = self.hex4()?;
        if !(0xD800..0xE000).contains(&high) {
            return char::from_u32(high);
        }
        if high < 0xDC00 && self.bytes.get(self.position..self.position + 2) == Some(b"\\u") {
            let saved = self.position;
            self.position += 2;
            let low = self.hex4()?;
            if (0xDC00..0xE000).contains(&low) {
                return char::from_u32(0x10000 + ((high - 0xD800) << 10) + (low - 0xDC00));
            }
            self.position = saved;
        }
        Some('\u{FFFD}')
    }

    fn hex4(&mut self) -> Option<u32> {
        let digits = std::str::from_utf8(self.bytes.get(self.position..self.position + 4)?).ok()?;
        if !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        self.position += 4;
        u32::from_str_radix(digits, 16).ok()
    }

    /// Reads a number following the JSON grammar.
    fn number(&mut self) -> Option<&str> {
        let start = self.position;
        let digits = |reader: &mut Self| {
            let from = reader.position;
            while reader.bytes.get(reader.position).is_some_and(u8::is_ascii_digit) {
                reader.position += 1;
            }
            reader.position > from
        };
        if self.bytes.get(self.position) == Some(&b'-') {
            self.position += 1;
        }
        if self.bytes.get(self.position) == Some(&b'0') {
            self.position += 1;
        } else if !digits(self) {
            return None;
        }
        if self.bytes.get(self.position) == Some(&b'.') {
            self.position += 1;
            if !digits(self) {
                return None;
            }
        }
        if matches!(self.bytes.get(self.position), Some(b'e' | b'E')) {
            self.position += 1;
            if matches!(self.bytes.get(self.position), Some(b'+' | b'-')) {
                self.position += 1;
            }
            if !digits(self) {
                return None;
            }
        }
        // a number runs into the next token only through a delimiter
        if self
            .bytes
            .get(self.position)
            .is_some_and(|byte| byte.is_ascii_alphanumeric())
        {
            return None;
        }
        std::str::from_utf8(&self.bytes[start..self.position]).ok()
    }
}

/// Matches `^-?[0-9]+$`.
fn is_integer(text: &str) -> bool {
    let digits = text.strip_prefix('-').unwrap_or(text);
    !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
}

fn print_number(text: &str) -> Option<String> {
    if is_integer(text) {
        return text.parse::<i64>().ok().map(|number| number.to_string());
    }
    if text.contains(['e', 'E']) {
        return None;
    }
    let mut printed = text.parse::<f64>().ok()?.to_string();
    if !printed.contains('.') {
        printed.push_str(".0");
    }
    Some(printed)
}

#[cfg(test)]
mod tests {
    use super::{TestWithAnnotationToAttribute, print_json};
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&TestWithAnnotationToAttribute::new(None), source, expected);
    }

    #[test]
    fn keep_string_as_is() {
        check(
            r#"<?php

class KeepStringAsIs extends \PHPUnit\Framework\TestCase
{
    /**
     * @testWith ["2", 2, "null", "true", "false", true, false]
     *           ["benjamin.sisko@ds9.example.com"]
     */
    public function testSomething(string $userId): void
    {
    }
}"#,
            r#"<?php

class KeepStringAsIs extends \PHPUnit\Framework\TestCase
{
    #[\PHPUnit\Framework\Attributes\TestWith(['2', 2, 'null', 'true', 'false', true, false])]
    #[\PHPUnit\Framework\Attributes\TestWith(['benjamin.sisko@ds9.example.com'])]
    public function testSomething(string $userId): void
    {
    }
}"#,
        );
    }

    #[test]
    fn some_fixture() {
        check(
            r#"<?php

use PHPUnit\Framework\TestCase;

final class SomeFixture extends TestCase
{
    /**
     * @testWith ["foo"]
     *           ["bar"]
     */
    public function testOne(): void
    {
    }
}"#,
            r#"<?php

use PHPUnit\Framework\TestCase;

final class SomeFixture extends TestCase
{
    #[\PHPUnit\Framework\Attributes\TestWith(['foo'])]
    #[\PHPUnit\Framework\Attributes\TestWith(['bar'])]
    public function testOne(): void
    {
    }
}"#,
        );
    }

    #[test]
    fn some_fixture_with_test_attribute() {
        check(
            r#"<?php

use PHPUnit\Framework\TestCase;

final class SomeFixtureWithTestAttribute extends TestCase
{
    /**
     * @testWith ["foo"]
     *           ["bar"]
     */
    #[\PHPUnit\Framework\Attributes\Test]
    public function shouldDoSomething(): void
    {
    }
}"#,
            r#"<?php

use PHPUnit\Framework\TestCase;

final class SomeFixtureWithTestAttribute extends TestCase
{
    #[\PHPUnit\Framework\Attributes\Test]
    #[\PHPUnit\Framework\Attributes\TestWith(['foo'])]
    #[\PHPUnit\Framework\Attributes\TestWith(['bar'])]
    public function shouldDoSomething(): void
    {
    }
}"#,
        );
    }

    #[test]
    fn some_lower_cased() {
        check(
            r#"<?php

use PHPUnit\Framework\TestCase;

final class SomeLowerCased extends TestCase
{
    /**
     * @testwith ["rum"]
     * @testwith    ["fim"]
     */
    public function testOne(): void
    {
    }
}"#,
            r#"<?php

use PHPUnit\Framework\TestCase;

final class SomeLowerCased extends TestCase
{
    #[\PHPUnit\Framework\Attributes\TestWith(['rum'])]
    #[\PHPUnit\Framework\Attributes\TestWith(['fim'])]
    public function testOne(): void
    {
    }
}"#,
        );
    }

    #[test]
    fn the_most_complex_json() {
        check(
            r#"<?php

use PHPUnit\Framework\TestCase;

final class TheMostComplexJson extends TestCase
{
    /**
     * @testWith [{"day": "monday", "conditions": "sunny"}, ["day", "conditions"]]
     */
     public function testOne(): void
     {
     }
}"#,
            r#"<?php

use PHPUnit\Framework\TestCase;

final class TheMostComplexJson extends TestCase
{
    #[\PHPUnit\Framework\Attributes\TestWith([['day' => 'monday', 'conditions' => 'sunny'], ['day', 'conditions']])]
     public function testOne(): void
     {
     }
}"#,
        );
    }

    #[test]
    fn skips_invalid_json() {
        check(
            r#"<?php

final class InvalidJsonTest extends \PHPUnit\Framework\TestCase
{
    /**
     * @testWith ["foo"
     */
    public function testOne(): void
    {
    }
}"#,
            r#"<?php

final class InvalidJsonTest extends \PHPUnit\Framework\TestCase
{
    /**
     * @testWith ["foo"
     */
    public function testOne(): void
    {
    }
}"#,
        );
    }

    #[test]
    fn prints_json_like_go() {
        assert_eq!(
            print_json(r#"[1.50, -0, "\u00e9", null]"#).as_deref(),
            Some("[1.5, 0, 'é', null]")
        );
        assert_eq!(print_json("[1e5]"), None);
        assert_eq!(print_json("[1,]"), None);
        assert_eq!(print_json(r#"{"1": 2}"#), None);
        assert_eq!(print_json("[1] [2]"), None);
    }

    #[test]
    fn existing_attribute() {
        check(
            r#"<?php

namespace Rector\PHPUnit\Tests\AnnotationsToAttributes\Rector\ClassMethod\TestWithAnnotationToAttributeRector\Fixture;

use PHPUnit\Framework\Attributes\TestWith;
use PHPUnit\Framework\TestCase;

final class ExistingAttribute extends TestCase
{
    public function testOne()
    {
    }

    public function testTwo()
    {
    }

    /**
     * @testWith [1]
     * @testWith [2]
     */
    #[TestWith([1])]
    public function test()
    {
    }
}"#,
            r#"<?php

namespace Rector\PHPUnit\Tests\AnnotationsToAttributes\Rector\ClassMethod\TestWithAnnotationToAttributeRector\Fixture;

use PHPUnit\Framework\Attributes\TestWith;
use PHPUnit\Framework\TestCase;

final class ExistingAttribute extends TestCase
{
    public function testOne()
    {
    }

    public function testTwo()
    {
    }

    #[TestWith([1])]
    #[\PHPUnit\Framework\Attributes\TestWith([2])]
    public function test()
    {
    }
}"#,
        );
    }
}
