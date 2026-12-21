//! Escapes the dash that follows or precedes a `\w`, `\s` or `\d` class escape
//! in a regular expression, `[\w-.]` becoming `[\w\-.]`. PCRE2, which PHP 7.3
//! switched to, rejects such a dash as an invalid range.
//!
//! Only a quoted string literal that reads as a delimited pattern is touched.
//! A pattern with a `\Q` quote, a `(?#` comment or an escaped backslash is left
//! alone.

use php_parser::ast::Node;
use php_parser::token::Token;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk;

/// Escapes the dashes PCRE2 reads as an invalid range.
#[derive(Default)]
pub struct RegexDashEscape {
    pub php_version: Option<Version>,
}

impl RegexDashEscape {
    pub fn new(php_version: Option<Version>) -> Self {
        RegexDashEscape { php_version }
    }
}

impl Rule for RegexDashEscape {
    fn name(&self) -> &'static str {
        "regex-dash-escape"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["\\w", "\\s", "\\d"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .as_ref()
            .is_some_and(|version| version.less(&Version::new(7, 3)))
        {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            let Node::ScalarString(literal) = node else {
                return true;
            };
            let Some(token) = literal.string_tkn else {
                return true;
            };
            if let Some(escaped) = escape_dashes(token.bytes()) {
                let escaped: &'a [u8] = arena.alloc_slice_copy(&escaped);
                literal.string_tkn = Some(arena.alloc(Token {
                    value: Some(escaped),
                    ..*token
                }));
                literal.value = Some(escaped);
                changed = true;
            }
            true
        });
        changed
    }
}

/// The quoted literal with a backslash added before each dash to escape, or
/// none when there is none or the literal is no plain delimited pattern.
fn escape_dashes(raw: &[u8]) -> Option<Vec<u8>> {
    let (value, raw_indexes) = decode(raw)?;
    if !is_delimited_pattern(&value) {
        return None;
    }
    if contains(&value, br"\Q") || contains(&value, b"(?#") || contains(&value, br"\\") {
        return None;
    }
    let dashes: Vec<usize> = (0..value.len())
        .filter(|&index| {
            value[index] == b'-' && (follows_class_escape(&value, index) || precedes_class_escape(&value, index))
        })
        .map(|index| raw_indexes[index])
        .collect();
    if dashes.is_empty() {
        return None;
    }
    let mut escaped = raw.to_vec();
    for &raw_index in dashes.iter().rev() {
        escaped.insert(raw_index, b'\\');
    }
    Some(escaped)
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|window| window == needle)
}

/// A dash right after `\w`, `\s` or `\d` (any case) inside what may be a
/// character class, and not closing it.
fn follows_class_escape(value: &[u8], index: usize) -> bool {
    if index < 2 || value[index - 2] != b'\\' || !is_class_escape_letter(value[index - 1]) {
        return false;
    }
    if value.get(index + 1) == Some(&b']') {
        return false;
    }
    value[..index - 2].contains(&b'[')
}

/// An unescaped dash, not opening a class, right before `\w`, `\s` or `\d`
/// (any case) that closes the class, optionally with one `.` or `*` between.
fn precedes_class_escape(value: &[u8], index: usize) -> bool {
    if index < 1 || value[index - 1] == b'[' || value[index - 1] == b'\\' {
        return false;
    }
    let mut rest = &value[index + 1..];
    if rest.len() < 3 || rest[0] != b'\\' || !is_class_escape_letter(rest[1]) {
        return false;
    }
    rest = &rest[2..];
    if rest[0] == b'.' || rest[0] == b'*' {
        rest = &rest[1..];
    }
    rest.first() == Some(&b']')
}

fn is_class_escape_letter(letter: u8) -> bool {
    matches!(letter, b'w' | b'W' | b's' | b'S' | b'd' | b'D')
}

/// Whether a string reads as a PCRE pattern: a delimiter, the pattern, the
/// closing delimiter and only modifier letters.
fn is_delimited_pattern(value: &[u8]) -> bool {
    if value.len() < 2 {
        return false;
    }
    let opening = value[0];
    if matches!(opening, b'\\' | b' ' | b'\t' | b'\n' | b'\r') || opening.is_ascii_alphanumeric() || opening >= 0x80 {
        return false;
    }
    let closing = match opening {
        b'(' => b')',
        b'[' => b']',
        b'{' => b'}',
        b'<' => b'>',
        other => other,
    };
    let mut end = value.len();
    while end > 1 && value[end - 1].is_ascii_alphabetic() {
        end -= 1;
    }
    end > 1 && value[end - 1] == closing
}

/// The value of a quoted literal and, for each value byte, the offset of the
/// raw byte it came from. A double-quoted literal with an escape that turns
/// into another character, or a variable, is not decoded.
fn decode(raw: &[u8]) -> Option<(Vec<u8>, Vec<usize>)> {
    if raw.len() < 2 || (raw[0] != b'\'' && raw[0] != b'"') || raw[raw.len() - 1] != raw[0] {
        return None;
    }
    let quote = raw[0];
    let mut value = Vec::new();
    let mut raw_indexes = Vec::new();
    let mut index = 1;
    while index < raw.len() - 1 {
        let character = raw[index];
        if quote == b'"' && character == b'$' {
            return None;
        }
        if character != b'\\' || index + 1 >= raw.len() - 1 {
            value.push(character);
            raw_indexes.push(index);
            index += 1;
            continue;
        }
        let next = raw[index + 1];
        if next == b'\\' || next == quote || (quote == b'"' && next == b'$') {
            value.push(next);
            raw_indexes.push(index);
            index += 2;
            continue;
        }
        if quote == b'"' && b"nrtvef01234567xu".contains(&next) {
            return None;
        }
        value.push(character);
        raw_indexes.push(index);
        index += 1;
    }
    Some((value, raw_indexes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RegexDashEscape::default(), source, expected);
    }

    #[test]
    fn escapes_a_dash_after_a_class_escape() {
        check(
            r"<?php preg_match('#[\w-()]#', $text);",
            r"<?php preg_match('#[\w\-()]#', $text);",
        );
    }

    #[test]
    fn escapes_a_dash_in_a_double_quoted_pattern() {
        check(
            r##"<?php preg_match("#[\W-()]#", $text);"##,
            r##"<?php preg_match("#[\W\-()]#", $text);"##,
        );
    }

    #[test]
    fn escapes_a_dash_before_a_class_escape_closing_the_class() {
        check(
            r"<?php preg_match('/[a-z.-\d]/', $text);",
            r"<?php preg_match('/[a-z.\-\d]/', $text);",
        );
    }

    #[test]
    fn escapes_a_dash_next_to_an_escaped_quote() {
        check(
            r"<?php preg_replace('/[^[:alnum:]\s-\'\/]+/', '', $text);",
            r"<?php preg_replace('/[^[:alnum:]\s\-\'\/]+/', '', $text);",
        );
    }

    #[test]
    fn escapes_a_pattern_held_in_a_constant() {
        check(
            r"<?php class Foo { const PATTERN = '/^[a-z\d-_]+$/i'; }",
            r"<?php class Foo { const PATTERN = '/^[a-z\d\-_]+$/i'; }",
        );
    }

    #[test]
    fn keeps_a_dash_closing_the_class() {
        let source = r##"<?php preg_match("#[\s()-]#", $text);"##;
        check(source, source);
    }

    #[test]
    fn keeps_a_dash_opening_the_class() {
        let source = r##"<?php preg_match("#[-\W()]#", $text);"##;
        check(source, source);
    }

    #[test]
    fn keeps_a_dash_outside_any_class() {
        let source = r##"<?php preg_match("#^\d{4}-\d{2}-\d{2}$#", $text);"##;
        check(source, source);
    }

    #[test]
    fn keeps_an_escaped_backslash_before_w() {
        let source = r"<?php preg_match('/[\\\\w-z]/', $text);";
        check(source, source);
    }

    #[test]
    fn keeps_a_quoted_sequence() {
        let source = r"<?php preg_match('/\Q[\w-x]\E/', $text);";
        check(source, source);
    }

    #[test]
    fn keeps_text_that_is_no_delimited_pattern() {
        let source = r"<?php $help = 'use [\w-x] to match';";
        check(source, source);
    }

    #[test]
    fn keeps_a_double_quoted_pattern_with_a_newline_escape() {
        let source = r##"<?php preg_match("#[\w-()]\n#", $text);"##;
        check(source, source);
    }

    #[test]
    fn keeps_a_nowdoc() {
        let source = "<?php $code = <<<'CODE'\n#[\\w-()]#\nCODE;\n";
        check(source, source);
    }

    #[test]
    fn skips_old_version() {
        let source = r"<?php preg_match('#[\w-()]#', $text);";
        assert_rule(&RegexDashEscape::new(Some(Version::new(7, 2))), source, source);
    }
}
