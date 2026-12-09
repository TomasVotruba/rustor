//! Renames the label of a heredoc or nowdoc whose body contains it. Since PHP
//! 7.3 the closing label may be indented and need not end its line, so a body
//! line holding the label would close the string early. A fresh label -
//! `END_WRAP`, then `END_WRAP_1` and on - keeps the string as is.

use php_parser::ast::{Arena, Node, ScalarHeredoc};
use php_parser::version::Version;
use php_parser::visitor::walk_mut::for_each_child_mut;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::{indentation, token_text};
use rustor_base::rule::internal::tokens::with_value;

/// Renames a heredoc or nowdoc label its body contains.
#[derive(Default)]
pub struct SensitiveHereNowDoc {
    php_version: Option<Version>,
}

impl SensitiveHereNowDoc {
    pub fn new(php_version: Option<Version>) -> Self {
        SensitiveHereNowDoc { php_version }
    }
}

impl Rule for SensitiveHereNowDoc {
    fn name(&self) -> &'static str {
        "sensitive-here-now-doc"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 3)))
        {
            return false;
        }
        walk(context.arena, root, "")
    }
}

/// Visits every heredoc, knowing the indentation of the innermost statement
/// holding it. Returns whether it renamed any.
fn walk<'a>(arena: &'a Arena, node: &mut Node<'a>, indent: &str) -> bool {
    let own_indent;
    let indent = if node.kind().starts_with("Stmt") {
        own_indent = indentation(node);
        own_indent.as_str()
    } else {
        indent
    };
    let mut changed = false;
    // Rector visits only plain String_ heredocs, so an interpolated one is left alone
    if let Node::ScalarHeredoc(heredoc) = node
        && heredoc.open_heredoc_tkn.is_some()
        && heredoc.close_heredoc_tkn.is_some()
        && !is_interpolated(heredoc)
        && rename(arena, heredoc)
    {
        reindent(arena, heredoc, indent);
        changed = true;
    }
    for_each_child_mut(node, &mut |child| changed |= walk(arena, child, indent));
    changed
}

/// Lays the renamed heredoc out the way Rector prints it afresh: every body
/// line and the closing label indented to the statement. A body with an
/// escape, a variable sign or a control character is left as written.
fn reindent<'a>(arena: &'a Arena, heredoc: &mut ScalarHeredoc<'a>, indent: &str) {
    let Some(parts) = &mut heredoc.parts else {
        return;
    };
    if parts.len() != 1 {
        return;
    }
    let Node::ScalarEncapsedStringPart(part) = &mut parts[0] else {
        return;
    };
    let Some(string_token) = part.encapsed_str_tkn else {
        return;
    };
    let raw = String::from_utf8_lossy(string_token.bytes()).into_owned();
    if raw.contains(['\\', '$', '\t', '\u{c}', '\u{b}', '\r']) {
        return;
    }
    let Some(last_break) = raw.rfind('\n') else {
        return;
    };
    let closing_indent = &raw[last_break + 1..];
    if !closing_indent.trim_matches(' ').is_empty() {
        return;
    }
    let mut lines = Vec::new();
    for line in raw[..last_break].split('\n') {
        if !line.is_empty() && !line.starts_with(closing_indent) {
            return;
        }
        lines.push(format!("{indent}{}", line.strip_prefix(closing_indent).unwrap_or(line)));
    }
    let reindented = format!("{}\n{indent}", lines.join("\n"));
    let new_token = with_value(arena, string_token, &reindented);
    part.encapsed_str_tkn = Some(new_token);
    part.value = new_token.value;
}

/// Whether the heredoc body holds a variable or expression.
fn is_interpolated(heredoc: &ScalarHeredoc<'_>) -> bool {
    heredoc
        .parts
        .iter()
        .flatten()
        .any(|part| !matches!(part, Node::ScalarEncapsedStringPart(_)))
}

/// Gives the heredoc a label its body does not contain, when it contains the
/// current one, and reports whether it did.
fn rename<'a>(arena: &'a Arena, heredoc: &mut ScalarHeredoc<'a>) -> bool {
    let (Some(open), Some(close)) = (heredoc.open_heredoc_tkn, heredoc.close_heredoc_tkn) else {
        return false;
    };
    let opening = open.bytes();
    let Some((start, end)) = opening_label(opening) else {
        return false;
    };
    let label = &opening[start..end];
    let Some(closing_index) = last_index(close.bytes(), label) else {
        return false;
    };

    let mut body = Vec::new();
    for part in heredoc.parts.iter().flatten() {
        body.extend_from_slice(token_text(part).as_bytes());
    }
    if last_index(&body, label).is_none() {
        return false;
    }

    let label = String::from_utf8_lossy(label).into_owned();
    let mut new_label = format!("{label}_WRAP");
    let mut counter = 1;
    while last_index(&body, new_label.as_bytes()).is_some() {
        new_label = format!("{label}_WRAP_{counter}");
        counter += 1;
    }

    let opening_text = replace_at(opening, start, label.len(), &new_label);
    let closing_text = replace_at(close.bytes(), closing_index, label.len(), &new_label);
    heredoc.open_heredoc_tkn = Some(with_value(arena, open, &opening_text));
    heredoc.close_heredoc_tkn = Some(with_value(arena, close, &closing_text));
    true
}

/// The label span of a `<<<LABEL`, `<<<"LABEL"` or `<<<'LABEL'` opening token.
fn opening_label(opening: &[u8]) -> Option<(usize, usize)> {
    if !opening.starts_with(b"<<<") {
        return None;
    }
    let mut start = 3;
    while start < opening.len() && (opening[start] == b' ' || opening[start] == b'\t') {
        start += 1;
    }
    if start < opening.len() && (opening[start] == b'"' || opening[start] == b'\'') {
        start += 1;
    }
    let mut end = start;
    while end < opening.len() && is_label_byte(opening[end]) {
        end += 1;
    }
    (end != start).then_some((start, end))
}

fn is_label_byte(character: u8) -> bool {
    character == b'_' || character >= 0x80 || character.is_ascii_alphanumeric()
}

fn last_index(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(haystack.len());
    }
    haystack.windows(needle.len()).rposition(|window| window == needle)
}

fn replace_at(value: &[u8], start: usize, length: usize, replacement: &str) -> String {
    let mut replaced = Vec::with_capacity(value.len() - length + replacement.len());
    replaced.extend_from_slice(&value[..start]);
    replaced.extend_from_slice(replacement.as_bytes());
    replaced.extend_from_slice(&value[start + length..]);
    String::from_utf8_lossy(&replaced).into_owned()
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::SensitiveHereNowDoc;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&SensitiveHereNowDoc::new(None), source, expected);
    }

    #[test]
    fn renames_a_heredoc_label_its_body_contains() {
        check(
            "<?php\n$value = <<<PHP\n    PHP_2 name\nPHP;\n",
            "<?php\n$value = <<<PHP_WRAP\n    PHP_2 name\nPHP_WRAP;\n",
        );
    }

    #[test]
    fn indents_the_renamed_heredoc_to_its_statement_as_rector_prints_it_afresh() {
        check(
            "<?php\nfunction run()\n{\n    $value = <<<END\na\n\nENDING\nEND;\n}\n",
            "<?php\nfunction run()\n{\n    $value = <<<END_WRAP\n    a\n    \n    ENDING\n    END_WRAP;\n}\n",
        );
    }

    #[test]
    fn counts_up_past_a_label_the_body_also_contains() {
        check(
            "<?php\n$value = <<<PHP\n    PHP_WRAP_2\nPHP;\n",
            "<?php\n$value = <<<PHP_WRAP_1\n    PHP_WRAP_2\nPHP_WRAP_1;\n",
        );
    }

    #[test]
    fn renames_a_nowdoc_label() {
        check(
            "<?php\n$value = <<<'END'\na\nENDING\nEND;\n",
            "<?php\n$value = <<<'END_WRAP'\na\nENDING\nEND_WRAP;\n",
        );
    }

    #[test]
    fn renames_a_double_quoted_heredoc_label() {
        check(
            "<?php\n$value = <<<\"END\"\nENDING\nEND;\n",
            "<?php\n$value = <<<\"END_WRAP\"\nENDING\nEND_WRAP;\n",
        );
    }

    #[test]
    fn skips_an_interpolated_heredoc_as_rector_does() {
        check(
            "<?php\n$value = <<<JS\n * MauticJS {$year}\nJS;\n",
            "<?php\n$value = <<<JS\n * MauticJS {$year}\nJS;\n",
        );
    }

    #[test]
    fn keeps_a_label_the_body_does_not_contain() {
        check(
            "<?php\n$value = <<<END\nsome text\nEND;\n",
            "<?php\n$value = <<<END\nsome text\nEND;\n",
        );
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php\n$value = <<<END\nENDING\nEND;\n";
        assert_rule(&SensitiveHereNowDoc::new(Some(Version::new(7, 2))), source, source);
    }
}
