//! Moves the `@testWith` rows of a test method into a new data provider
//! method, which the test then names in `@dataProvider`. The provider is
//! static, as PHPUnit 10 deprecates and 11 rejects an instance one.

use std::sync::Arc;

use php_parser::ast::{Arena, Node, StmtClass};
use php_parser::version::Version;
use php_parser::{Config, parse};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::blankline;
use rustor_base::rule::internal::docblock::{
    count_tags, doc_comment, method_leading_token, method_leading_token_mut, tidy, update,
};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{indentation, inspect_mut, set_leading_trivia};
use rustor_base::rule::internal::phpunit::TestClasses;
use rustor_base::rule::internal::tokens;

/// Turns `@testWith` annotations into data provider methods.
#[derive(Default)]
pub struct TestWithToDataProvider {
    class_registry: Option<Arc<Registry>>,
}

impl TestWithToDataProvider {
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for TestWithToDataProvider {
    fn name(&self) -> &'static str {
        "test-with-to-data-provider"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["@testwith"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            if !test_classes.is_test_case(class) {
                return true;
            }
            let methods: Vec<usize> = class.stmts.iter().flatten().filter_map(method_key).collect();
            for method in methods {
                changed |= refactor_method(context.arena, class, method);
            }
            true
        });
        changed
    }
}

/// The address of a method statement, which stays put while the statement
/// list around it changes.
fn method_key(statement: &Node<'_>) -> Option<usize> {
    match statement {
        Node::StmtClassMethod(method) => Some(&**method as *const _ as usize),
        _ => None,
    }
}

/// Moves one method's `@testWith` rows into a provider, telling whether it did.
fn refactor_method<'a>(arena: &'a Arena, class: &mut StmtClass<'a>, key: usize) -> bool {
    let Some(index) = class
        .stmts
        .iter()
        .flatten()
        .position(|statement| method_key(statement) == Some(key))
    else {
        return false;
    };
    let Some(Node::StmtClassMethod(method)) = class.stmts.as_ref().and_then(|statements| statements.get(index)) else {
        return false;
    };
    let Some((doc_index, comment)) = doc_comment(method_leading_token(method)) else {
        return false;
    };
    if count_tags(comment, "@dataProvider") > 0 {
        return false;
    }
    let Some(method_name) = identifier_name(method.name.as_ref()) else {
        return false;
    };
    let provider_name = format!(
        "dataProvider{}",
        upper_first(method_name.strip_prefix("test").unwrap_or(method_name))
    );
    if declares_method(class, &provider_name) {
        return false;
    }
    let Some((mut lines, rows)) = extract_test_with(comment) else {
        return false;
    };
    if rows.is_empty() {
        return false;
    }
    let Some(provider) = build_provider(arena, class, &provider_name, &rows) else {
        return false;
    };
    let tag_line = format!("{}@dataProvider {provider_name}", tag_prefix(comment));
    let last = lines.len() - 1;
    lines.insert(last, &tag_line);
    let new_comment = tidy(&lines.join("\n"));

    let Some(Node::StmtClassMethod(method)) = class.stmts.as_mut().and_then(|statements| statements.get_mut(index))
    else {
        return false;
    };
    if let Some(carrier) = method_leading_token_mut(method) {
        update(arena, carrier, doc_index, &new_comment);
    }
    insert_as_first_method(arena, class, provider);
    true
}

/// Removes the `@testWith` tags and their continuation lines from a
/// multi-line docblock, returning the remaining lines and every data row they
/// held, in order, each printed as a PHP array. None when a row is no JSON
/// array or a tag shares a line with the docblock's opener or closer.
fn extract_test_with(comment: &str) -> Option<(Vec<&str>, Vec<String>)> {
    let lines: Vec<&str> = comment.split('\n').collect();
    if lines.len() < 3 {
        return None;
    }
    let mut kept = Vec::new();
    let mut rows = Vec::new();
    let mut in_tag = false;
    for (index, line) in lines.iter().enumerate() {
        let mut text = strip_line(line);
        let is_outer = index == 0 || index == lines.len() - 1;
        if let Some(value) = test_with_value(text) {
            if is_outer {
                return None;
            }
            in_tag = true;
            if value.is_empty() {
                continue;
            }
            text = value;
        } else if in_tag && (is_outer || text.is_empty() || text.starts_with('@')) {
            in_tag = false;
        }
        if !in_tag {
            kept.push(*line);
            continue;
        }
        rows.push(php_array_from_json(text)?);
    }
    Some((kept, rows))
}

fn test_with_value(text: &str) -> Option<&str> {
    ["@testWith", "@testwith"].iter().find_map(|tag| {
        let rest = text.strip_prefix(tag)?;
        (rest.is_empty() || rest.starts_with([' ', '\t'])).then(|| rest.trim())
    })
}

fn strip_line(line: &str) -> &str {
    let text = line.trim();
    let text = text.strip_prefix("/**").unwrap_or(text);
    let text = text.strip_suffix("*/").unwrap_or(text);
    let text = text.strip_prefix('*').unwrap_or(text);
    text.trim()
}

/// What precedes the `@testWith` tag on its line, the `*` gutter the new
/// `@dataProvider` line is written with.
fn tag_prefix(comment: &str) -> &str {
    comment
        .split('\n')
        .find(|line| test_with_value(strip_line(line)).is_some())
        .and_then(|line| line.find('@').map(|index| &line[..index]))
        .unwrap_or(" * ")
}

/// Prints a JSON array as a PHP array literal, objects becoming arrays with
/// string keys in their written order, numbers as written.
fn php_array_from_json(text: &str) -> Option<String> {
    let mut json = Json {
        bytes: text.as_bytes(),
        position: 0,
    };
    json.skip_whitespace();
    if json.peek() != Some(b'[') {
        return None;
    }
    let printed = json.value()?;
    json.skip_whitespace();
    (json.position == json.bytes.len()).then_some(printed)
}

struct Json<'s> {
    bytes: &'s [u8],
    position: usize,
}

impl Json<'_> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.position).copied()
    }

    fn skip_whitespace(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.position += 1;
        }
    }

    fn eat(&mut self, byte: u8) -> bool {
        self.skip_whitespace();
        let found = self.peek() == Some(byte);
        if found {
            self.position += 1;
        }
        found
    }

    fn value(&mut self) -> Option<String> {
        self.skip_whitespace();
        match self.peek()? {
            open @ (b'[' | b'{') => {
                self.position += 1;
                let close = if open == b'[' { b']' } else { b'}' };
                let mut items = Vec::new();
                if !self.eat(close) {
                    loop {
                        let key = if open == b'{' {
                            self.skip_whitespace();
                            let key = single_quoted(&self.string()?);
                            if !self.eat(b':') {
                                return None;
                            }
                            format!("{key} => ")
                        } else {
                            String::new()
                        };
                        items.push(key + &self.value()?);
                        if self.eat(close) {
                            break;
                        }
                        if !self.eat(b',') {
                            return None;
                        }
                    }
                }
                Some(format!("[{}]", items.join(", ")))
            }
            b'"' => {
                let value = self.string()?;
                if value.contains(['\\', '$', '"']) || value.chars().any(|character| character < ' ') {
                    Some(single_quoted(&value))
                } else {
                    Some(format!("\"{value}\""))
                }
            }
            b't' => self.literal("true"),
            b'f' => self.literal("false"),
            b'n' => self.literal("null"),
            b'-' | b'0'..=b'9' => self.number(),
            _ => None,
        }
    }

    fn literal(&mut self, word: &str) -> Option<String> {
        let found = self.bytes[self.position..].starts_with(word.as_bytes());
        found.then(|| {
            self.position += word.len();
            word.to_string()
        })
    }

    fn digits(&mut self) -> usize {
        let start = self.position;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.position += 1;
        }
        self.position - start
    }

    fn number(&mut self) -> Option<String> {
        let start = self.position;
        if self.peek() == Some(b'-') {
            self.position += 1;
        }
        if self.peek() == Some(b'0') {
            self.position += 1;
        } else if self.digits() == 0 {
            return None;
        }
        if self.peek() == Some(b'.') {
            self.position += 1;
            if self.digits() == 0 {
                return None;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.position += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.position += 1;
            }
            if self.digits() == 0 {
                return None;
            }
        }
        String::from_utf8(self.bytes[start..self.position].to_vec()).ok()
    }

    fn string(&mut self) -> Option<String> {
        if self.peek() != Some(b'"') {
            return None;
        }
        self.position += 1;
        let mut value = Vec::new();
        loop {
            let byte = self.peek()?;
            self.position += 1;
            match byte {
                b'"' => break,
                b'\\' => {
                    let escaped = self.peek()?;
                    self.position += 1;
                    let character = match escaped {
                        b'"' => '"',
                        b'\\' => '\\',
                        b'/' => '/',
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
        String::from_utf8(value).ok()
    }

    /// The character of a `\uXXXX` escape, a surrogate pair joined, a lone
    /// surrogate replaced as Go's decoder does.
    fn unicode_escape(&mut self) -> Option<char> {
        let first = self.hex4()?;
        if !(0xD800..0xDC00).contains(&first) {
            return Some(char::from_u32(first).unwrap_or('\u{FFFD}'));
        }
        if self.bytes[self.position..].starts_with(b"\\u") {
            let saved = self.position;
            self.position += 2;
            if let Some(second) = self.hex4()
                && (0xDC00..0xE000).contains(&second)
            {
                return char::from_u32(0x10000 + ((first - 0xD800) << 10) + (second - 0xDC00));
            }
            self.position = saved;
        }
        Some('\u{FFFD}')
    }

    fn hex4(&mut self) -> Option<u32> {
        let digits = self.bytes.get(self.position..self.position + 4)?;
        let value = u32::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()?;
        if !digits.iter().all(u8::is_ascii_hexdigit) {
            return None;
        }
        self.position += 4;
        Some(value)
    }
}

fn single_quoted(value: &str) -> String {
    format!("'{}'", value.replace('\\', "\\\\").replace('\'', "\\'"))
}

/// Parses `public static function name() { return [...]; }`, indented like
/// the class's methods.
fn build_provider<'a>(arena: &'a Arena, class: &StmtClass<'a>, name: &str, rows: &[String]) -> Option<Node<'a>> {
    let indent = class
        .stmts
        .iter()
        .flatten()
        .find(|statement| matches!(statement, Node::StmtClassMethod(_)))
        .map_or_else(|| "    ".to_string(), indentation);
    let unit = if indent.starts_with('\t') { "\t" } else { "    " };
    let source = format!(
        "<?php class Provider\n{{\n{indent}public static function {name}()\n{indent}{{\n{indent}{unit}return [{}];\n{indent}}}\n}}",
        rows.join(", ")
    );
    let source: &'a str = arena.alloc_str(&source);
    let config = Config {
        version: Some(Version::new(8, 4)),
    };
    let Some(Node::Root(root)) = parse(arena, source.as_bytes(), config).ok()?.root else {
        return None;
    };
    let mut statements = root.stmts.take()?;
    if statements.len() != 1 {
        return None;
    }
    let Node::StmtClass(provider_class) = statements.pop()? else {
        return None;
    };
    let mut members = provider_class.stmts.take()?;
    if members.len() != 1 {
        return None;
    }
    members
        .pop()
        .filter(|member| matches!(member, Node::StmtClassMethod(_)))
}

/// Puts the provider ahead of the first method, or below the first run of
/// properties when that comes earlier, no blank line around it.
fn insert_as_first_method<'a>(arena: &'a Arena, class: &mut StmtClass<'a>, mut provider: Node<'a>) {
    let Some(statements) = class.stmts.as_mut() else {
        return;
    };
    let position = statements
        .iter()
        .enumerate()
        .find_map(|(index, statement)| match statement {
            Node::StmtClassMethod(_) => Some(index),
            Node::StmtPropertyList(_) if !matches!(statements.get(index + 1), Some(Node::StmtPropertyList(_))) => {
                Some(index + 1)
            }
            _ => None,
        });
    let Some(position) = position else {
        return;
    };
    let indent = statements
        .get(position)
        .or(statements.last())
        .map(indentation)
        .unwrap_or_default();
    set_leading_trivia(arena, &mut provider, tokens::whitespace(arena, &format!("\n{indent}")));
    if position == 0 {
        blankline::collapse_before(arena, &mut statements[0]);
    }
    statements.insert(position, provider);
}

fn declares_method(class: &StmtClass<'_>, name: &str) -> bool {
    class.stmts.iter().flatten().any(|statement| {
        matches!(statement, Node::StmtClassMethod(method)
            if identifier_name(method.name.as_ref()).is_some_and(|own| own.eq_ignore_ascii_case(name)))
    })
}

fn upper_first(value: &str) -> String {
    let mut upper = value.to_string();
    if let Some(first) = upper.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    upper
}

#[cfg(test)]
mod tests {
    use super::TestWithToDataProvider;
    use rustor_base::testing::assert_rule;

    const HEADER: &str = "<?php use PHPUnit\\Framework\\TestCase;\n\nclass MyTest extends TestCase\n{\n";

    fn check(source: &str, expected: &str) {
        assert_rule(
            &TestWithToDataProvider::default(),
            &format!("{HEADER}{source}"),
            &format!("{HEADER}{expected}"),
        );
    }

    #[test]
    fn moves_single_line_rows_into_a_provider() {
        check(
            "    /**\n     * @testWith    [0, 0, 0]\n     * @testWith    [1, 1, 3]\n     */\n    public function testFoo(int $a, int $b, int $expected)\n    {\n    }\n}",
            "    public static function dataProviderFoo()\n    {\n        return [[0, 0, 0], [1, 1, 3]];\n    }\n    /**\n     * @dataProvider dataProviderFoo\n     */\n    public function testFoo(int $a, int $b, int $expected)\n    {\n    }\n}",
        );
    }

    #[test]
    fn moves_the_continuation_rows_of_one_tag() {
        check(
            "    /**\n     * @test\n     * @testWith    [0, 0]\n     *              [0, 1]\n     */\n    public function sums(int $a, int $b)\n    {\n    }\n}",
            "    public static function dataProviderSums()\n    {\n        return [[0, 0], [0, 1]];\n    }\n    /**\n     * @test\n     * @dataProvider dataProviderSums\n     */\n    public function sums(int $a, int $b)\n    {\n    }\n}",
        );
    }

    #[test]
    fn prints_objects_as_keyed_arrays_and_keeps_scalars() {
        check(
            "    /**\n     * @testWith    [{\"fieldA\":\"foo\", \"fieldC\":1}, 2.2, true, null, \"a$b\"]\n     */\n    public function testValues($value)\n    {\n    }\n}",
            "    public static function dataProviderValues()\n    {\n        return [[['fieldA' => \"foo\", 'fieldC' => 1], 2.2, true, null, 'a$b']];\n    }\n    /**\n     * @dataProvider dataProviderValues\n     */\n    public function testValues($value)\n    {\n    }\n}",
        );
    }

    #[test]
    fn puts_the_provider_ahead_of_the_first_method() {
        check(
            "    public function testFirst()\n    {\n    }\n\n    /**\n     * @testWith [1]\n     */\n    public function testFoo($value)\n    {\n    }\n\n    public function testLast()\n    {\n    }\n}",
            "    public static function dataProviderFoo()\n    {\n        return [[1]];\n    }\n    public function testFirst()\n    {\n    }\n\n    /**\n     * @dataProvider dataProviderFoo\n     */\n    public function testFoo($value)\n    {\n    }\n\n    public function testLast()\n    {\n    }\n}",
        );
    }

    #[test]
    fn skips_a_row_that_is_no_json_array() {
        check(
            "    /**\n     * @testWith    {\"a\": 1}\n     */\n    public function testFoo($value)\n    {\n    }\n}",
            "    /**\n     * @testWith    {\"a\": 1}\n     */\n    public function testFoo($value)\n    {\n    }\n}",
        );
    }

    #[test]
    fn skips_when_the_provider_name_is_taken() {
        check(
            "    /**\n     * @testWith    [1]\n     */\n    public function testFoo($value)\n    {\n    }\n\n    public static function dataProviderFoo()\n    {\n    }\n}",
            "    /**\n     * @testWith    [1]\n     */\n    public function testFoo($value)\n    {\n    }\n\n    public static function dataProviderFoo()\n    {\n    }\n}",
        );
    }

    #[test]
    fn skips_a_method_without_testwith() {
        check(
            "    public function testFoo(int $a)\n    {\n    }\n}",
            "    public function testFoo(int $a)\n    {\n    }\n}",
        );
    }
}
