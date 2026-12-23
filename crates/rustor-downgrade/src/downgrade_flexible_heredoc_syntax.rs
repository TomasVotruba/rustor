//! Rewrites a heredoc or nowdoc in the PHP 7.3 flexible syntax - an indented
//! closing label, or one followed by more code on its line - into the older
//! form: the body and closing label moved to the start of their lines and the
//! label on a line of its own.

use std::collections::HashMap;

use php_parser::ast::{Arena, Node, ScalarHeredoc};
use php_parser::token::Token;
use php_parser::visitor::printer::Printer;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::{inspect_mut, token_text};
use rustor_base::rule::internal::phpstring::{decode_heredoc, encode_heredoc};

/// Downgrades flexible heredoc and nowdoc syntax.
#[derive(Default)]
pub struct DowngradeFlexibleHeredocSyntax;

impl Rule for DowngradeFlexibleHeredocSyntax {
    fn name(&self) -> &'static str {
        "downgrade-flexible-heredoc-syntax"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["<<<"]
    }

    /// As Rector reprints the body from its value, a heredoc's literal text is
    /// re-escaped the way its printer writes it, so `\n` turns into a real line
    /// break; interpolations stay as written. A heredoc with an interpolation
    /// spanning lines is left alone.
    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut printer = Printer::new(std::vec::Vec::new());
        if printer.print(root).is_err() {
            return false;
        }
        let source = printer.into_inner();
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::ScalarHeredoc(heredoc) = node {
                changed |= downgrade(arena, heredoc, &source);
            }
            true
        });
        changed
    }
}

/// Rewrites the heredoc, reporting whether it did.
fn downgrade<'a>(arena: &'a Arena, heredoc: &mut ScalarHeredoc<'a>, source: &[u8]) -> bool {
    let Some(position) = heredoc.position else {
        return false;
    };
    let parts_count = heredoc.parts.as_ref().map_or(0, |parts| parts.len());
    if parts_count == 0 {
        return false;
    }
    let Some(indent) = closing_indent(heredoc) else {
        return false;
    };
    if indent.is_empty() && followed_by_newline(source, position.end_pos) {
        return false;
    }
    let mut texts: HashMap<usize, std::vec::Vec<u8>> = HashMap::new();
    for (index, part) in heredoc.parts.as_deref().unwrap_or_default().iter().enumerate() {
        if let Node::ScalarEncapsedStringPart(part) = part {
            texts.insert(index, unindent(part.value.unwrap_or_default(), &indent, index == 0));
        }
    }
    if !token_value(heredoc.open_heredoc_tkn).contains(&b'\'') {
        reescape(heredoc, &mut texts);
    }
    if let Some(parts) = heredoc.parts.as_mut() {
        for (index, part) in parts.iter_mut().enumerate() {
            let (Node::ScalarEncapsedStringPart(part), Some(text)) = (part, texts.get(&index)) else {
                continue;
            };
            let value: &'a [u8] = arena.alloc_slice_copy(text);
            part.value = Some(value);
            if let Some(token) = part.encapsed_str_tkn {
                part.encapsed_str_tkn = Some(with_bytes(arena, token, value));
            }
        }
    }
    if let Some(token) = heredoc.close_heredoc_tkn {
        let mut value = token_value(Some(token)).to_vec();
        value.push(b'\n');
        heredoc.close_heredoc_tkn = Some(with_bytes(arena, token, arena.alloc_slice_copy(&value)));
    }
    true
}

fn with_bytes<'a>(arena: &'a Arena, token: &Token<'a>, value: &'a [u8]) -> &'a Token<'a> {
    arena.alloc(Token {
        value: Some(value),
        ..*token
    })
}

fn token_value<'a>(token: Option<&Token<'a>>) -> &'a [u8] {
    token.and_then(|token| token.value).unwrap_or_default()
}

/// The label of the opening token, without `<<<`, whitespace and the quotes
/// given in trimmed.
fn label<'a>(heredoc: &ScalarHeredoc<'a>, trimmed: &[u8]) -> &'a [u8] {
    let open = token_value(heredoc.open_heredoc_tkn);
    let open = open.strip_prefix(b"<<<").unwrap_or(open).trim_ascii();
    let start = open
        .iter()
        .position(|byte| !trimmed.contains(byte))
        .unwrap_or(open.len());
    let end = open
        .iter()
        .rposition(|byte| !trimmed.contains(byte))
        .map_or(start, |end| end + 1);
    &open[start..end.max(start)]
}

/// The whitespace before the closing label, which ends the last string part,
/// or none when the heredoc has a shape it does not know.
fn closing_indent(heredoc: &ScalarHeredoc<'_>) -> Option<std::vec::Vec<u8>> {
    let label = label(heredoc, b"'\"");
    if label.is_empty() || token_value(heredoc.close_heredoc_tkn) != label {
        return None;
    }
    let parts = heredoc.parts.as_deref().unwrap_or_default();
    for part in parts {
        if !matches!(part, Node::ScalarEncapsedStringPart(_)) && token_text(part).contains('\n') {
            return None;
        }
    }
    let Some(Node::ScalarEncapsedStringPart(last)) = parts.last() else {
        return None;
    };
    let text = last.value.unwrap_or_default();
    let line_start = text
        .iter()
        .rposition(|&byte| byte == b'\n')
        .map_or(0, |index| index + 1);
    if line_start == 0 && parts.len() > 1 {
        return None;
    }
    let indent = &text[line_start..];
    if !indent.iter().all(|&byte| byte == b' ' || byte == b'\t') {
        return None;
    }
    Some(indent.to_vec())
}

/// Rewrites each literal part of a heredoc body from its value, the way
/// Rector's printer escapes it. It keeps the parts as written when a value
/// cannot be read, or when the new text would end the heredoc early or turn a
/// `{` before an interpolation into the start of one.
fn reescape(heredoc: &ScalarHeredoc<'_>, texts: &mut HashMap<usize, std::vec::Vec<u8>>) {
    let label = label(heredoc, b"\"");
    let parts = heredoc.parts.as_deref().unwrap_or_default();
    let mut escaped = HashMap::new();
    for (index, part) in parts.iter().enumerate() {
        if !matches!(part, Node::ScalarEncapsedStringPart(_)) {
            continue;
        }
        let Some(value) = texts.get(&index).and_then(|text| decode_heredoc(text)) else {
            return;
        };
        let text = encode_heredoc(&value);
        if text.ends_with(b"{") && index + 1 < parts.len() {
            return;
        }
        if text.split(|&byte| byte == b'\n').any(|line| ends_heredoc(line, label)) {
            return;
        }
        escaped.insert(index, text);
    }
    texts.extend(escaped);
}

/// Whether a body line would read as the closing label.
fn ends_heredoc(line: &[u8], label: &[u8]) -> bool {
    let start = line
        .iter()
        .position(|&byte| byte != b' ' && byte != b'\t')
        .unwrap_or(line.len());
    let Some(rest) = line[start..].strip_prefix(label) else {
        return false;
    };
    let Some(&next) = rest.first() else {
        return true;
    };
    next != b'_' && next < 0x80 && !next.is_ascii_alphanumeric()
}

/// Strips indent from the start of every line of a string part; the first
/// part starts at a line start.
fn unindent(text: &[u8], indent: &[u8], starts_line: bool) -> std::vec::Vec<u8> {
    if indent.is_empty() {
        return text.to_vec();
    }
    let mut result = std::vec::Vec::with_capacity(text.len());
    for (index, line) in text.split(|&byte| byte == b'\n').enumerate() {
        if index > 0 {
            result.push(b'\n');
        }
        if index == 0 && !starts_line {
            result.extend_from_slice(line);
        } else {
            result.extend_from_slice(line.strip_prefix(indent).unwrap_or(line));
        }
    }
    result
}

/// Whether the closing label ends its line, a semicolon aside, as the pre-7.3
/// syntax requires.
fn followed_by_newline(source: &[u8], end: i32) -> bool {
    let Ok(end) = usize::try_from(end) else {
        return false;
    };
    let Some(rest) = source.get(end..) else {
        return false;
    };
    let rest = rest.strip_prefix(b";").unwrap_or(rest);
    rest.first().is_none_or(|&byte| byte == b'\n')
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeFlexibleHeredocSyntax;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradeFlexibleHeredocSyntax, Version::new(8, 4), source, expected);
    }

    #[test]
    fn moves_an_indented_body_and_label_to_the_line_start() {
        check(
            r#"<?php
function run()
{
    $query = <<<SQL
    SELECT *
      FROM "table"
    SQL;
}"#,
            r#"<?php
function run()
{
    $query = <<<SQL
SELECT *
  FROM "table"
SQL
;
}"#,
        );
    }

    #[test]
    fn puts_a_label_followed_by_code_on_its_own_line() {
        check(
            "<?php
$text = sprintf(<<<EOS
test %s
EOS, 'more');",
            "<?php
$text = sprintf(<<<EOS
test %s
EOS
, 'more');",
        );
    }

    #[test]
    fn keeps_interpolations() {
        check(
            "<?php
$this->setOnClick(<<<JAVASCRIPT
    document.getElementById('{$this->getHtmlId()}').value = '';

    JAVASCRIPT);",
            "<?php
$this->setOnClick(<<<JAVASCRIPT
document.getElementById('{$this->getHtmlId()}').value = '';

JAVASCRIPT
);",
        );
    }

    #[test]
    fn re_escapes_the_body_from_its_value_as_rector_prints_it() {
        check(
            r#"<?php
$code = <<<EOT
    \x41\"\t\101
    }\n
    EOT;"#,
            r#"<?php
$code = <<<EOT
A\\"\tA
}

EOT
;"#,
        );
    }

    #[test]
    fn keeps_escapes_that_would_end_the_heredoc_early() {
        check(
            r"<?php
$code = <<<EOT
    a
    \x45OT
    EOT;",
            r"<?php
$code = <<<EOT
a
\x45OT
EOT
;",
        );
    }

    #[test]
    fn keeps_the_escapes_of_a_nowdoc() {
        check(
            r"<?php
$code = <<<'CODE'
    a\n
    CODE;",
            r"<?php
$code = <<<'CODE'
a\n
CODE
;",
        );
    }

    #[test]
    fn moves_a_nowdoc() {
        check(
            "<?php
$code = <<<'CODE'
    <?php echo 1;
    CODE;",
            "<?php
$code = <<<'CODE'
<?php echo 1;
CODE
;",
        );
    }

    #[test]
    fn leaves_a_label_ending_its_line_alone() {
        let source = "<?php
$good = <<<EOS
test
EOS;
$other = [<<<EOS
test
EOS
, 1];";
        check(source, source);
    }
}
