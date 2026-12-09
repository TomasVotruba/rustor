//! Normalises annotation comments: a `/*` comment carrying a docblock tag opens
//! with `/**`, and a doc comment holding a lone `@var <type> $name` folds onto
//! one line.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::commentwalk::{self, Edit};

/// The tags that mark a block comment as an annotation, `phpstan-` and `psalm-`
/// prefixes aside.
const ANNOTATION_TAGS: [&str; 21] = [
    "var",
    "param",
    "return",
    "returns",
    "type",
    "throws",
    "throw",
    "deprecated",
    "see",
    "link",
    "method",
    "property",
    "property-read",
    "property-write",
    "template",
    "extends",
    "implements",
    "mixin",
    "inheritdoc",
    "internal",
    "api",
];

/// Normalises the opening and the line count of annotation comments.
pub struct ReformatDocblocks;

impl Rule for ReformatDocblocks {
    fn name(&self) -> &'static str {
        "reformat-docblocks"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        commentwalk::edit(context.arena, root, &mut |comment| {
            let mut reformatted = comment.to_string();
            if let Some(promoted) = promote_to_doc_block(&reformatted) {
                reformatted = promoted;
            }
            if let Some(collapsed) = collapse_inline_var(&reformatted) {
                reformatted = collapsed;
            }
            if reformatted == comment {
                Edit::Keep
            } else {
                changed = true;
                Edit::Rewrite(reformatted)
            }
        });
        changed
    }
}

/// The comment opening with `/**`, when it opens with a lone `/*` and carries a
/// docblock tag.
fn promote_to_doc_block(comment: &str) -> Option<String> {
    let rest = comment.strip_prefix("/*")?;
    if comment.starts_with("/**") || !has_annotation_tag(comment) {
        return None;
    }
    Some(format!("/**{rest}"))
}

/// Whether the text holds a known tag whose `@` follows no word character, so
/// an email address is not taken for a tag.
fn has_annotation_tag(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.iter().enumerate().any(|(index, &byte)| {
        byte == b'@' && (index == 0 || !is_word(bytes[index - 1])) && tag_follows(&bytes[index + 1..])
    })
}

/// Whether the bytes open with a known tag ending at a word boundary.
fn tag_follows(rest: &[u8]) -> bool {
    let ends_at_boundary = |length: usize| {
        let before = length > 0 && is_word(rest[length - 1]);
        let after = rest.get(length).is_some_and(|&byte| is_word(byte));
        before != after
    };
    if ANNOTATION_TAGS
        .iter()
        .any(|tag| rest.starts_with(tag.as_bytes()) && ends_at_boundary(tag.len()))
    {
        return true;
    }
    ["phpstan-", "psalm-"].iter().any(|prefix| {
        if !rest.starts_with(prefix.as_bytes()) {
            return false;
        }
        let run = rest[prefix.len()..]
            .iter()
            .take_while(|&&byte| is_word(byte) || byte == b'-')
            .count();
        (1..=run).any(|length| ends_at_boundary(prefix.len() + length))
    })
}

/// The doc comment folded onto one line, when its sole content is a plain
/// `@var <type> $name` line.
fn collapse_inline_var(comment: &str) -> Option<String> {
    if !comment.starts_with("/**") || !comment.ends_with("*/") {
        return None;
    }
    let inner = comment.strip_prefix("/**")?;
    let inner = inner.strip_suffix("*/").unwrap_or(inner);

    let meaningful: Vec<&str> = inner
        .split('\n')
        .map(|line| {
            let content = line.trim();
            content.strip_prefix('*').unwrap_or(content).trim()
        })
        .filter(|content| !content.is_empty())
        .collect();
    let [line] = meaningful.as_slice() else {
        return None;
    };

    let (type_text, name) = inline_var(line)?;
    Some(format!("/** @var {type_text} {name} */"))
}

/// The type and the variable of a `@var <type> $name` line, the type being
/// everything up to the trailing variable.
fn inline_var(line: &str) -> Option<(&str, &str)> {
    let rest = line.strip_prefix("@var")?;
    let rest = rest.trim_end_matches(is_space);
    let name_length = rest.bytes().rev().take_while(|&byte| is_word(byte)).count();
    if name_length == 0 {
        return None;
    }
    let dollar = rest.len() - name_length - 1;
    if rest.as_bytes().get(dollar) != Some(&b'$') {
        return None;
    }
    let name = &rest[dollar..];
    let middle = &rest[..dollar];

    let trimmed = middle.trim_matches(is_space);
    let type_text = if trimmed.is_empty() {
        if middle.len() < 3 || middle.contains('\n') {
            return None;
        }
        &middle[middle.len() - 2..middle.len() - 1]
    } else {
        if !middle.starts_with(is_space) || !middle.ends_with(is_space) || trimmed.contains('\n') {
            return None;
        }
        trimmed
    };
    Some((type_text, name))
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// Whitespace as Go's `\s` sees it.
fn is_space(character: char) -> bool {
    matches!(character, ' ' | '\t' | '\n' | '\x0c' | '\r')
}

#[cfg(test)]
mod tests {
    use super::ReformatDocblocks;
    use rustor_base::testing::assert_rule;

    #[test]
    fn promotes_a_single_asterisk_inline_var() {
        assert_rule(
            &ReformatDocblocks,
            "<?php\n/* @var Foo $item */\n$item = get();",
            "<?php\n/** @var Foo $item */\n$item = get();",
        );
    }

    #[test]
    fn promotes_a_single_asterisk_param_block() {
        assert_rule(
            &ReformatDocblocks,
            "<?php\n/* @param Foo $item */\nfunction run($item) {}",
            "<?php\n/** @param Foo $item */\nfunction run($item) {}",
        );
    }

    #[test]
    fn collapses_a_multi_line_inline_var() {
        assert_rule(
            &ReformatDocblocks,
            "<?php\n/**\n * @var Foo $item\n */\n$item = get();",
            "<?php\n/** @var Foo $item */\n$item = get();",
        );
    }

    #[test]
    fn promotes_and_collapses_together() {
        assert_rule(
            &ReformatDocblocks,
            "<?php\n/*\n * @var Foo $item\n */\n$item = get();",
            "<?php\n/** @var Foo $item */\n$item = get();",
        );
    }

    #[test]
    fn keeps_a_generic_type_intact_when_collapsing() {
        assert_rule(
            &ReformatDocblocks,
            "<?php\n/**\n * @var array<int, string> $items\n */\n$items = get();",
            "<?php\n/** @var array<int, string> $items */\n$items = get();",
        );
    }

    #[test]
    fn leaves_a_plain_block_comment_without_a_tag() {
        assert_rule(
            &ReformatDocblocks,
            "<?php\n/* licence header */\n$item = get();",
            "<?php\n/* licence header */\n$item = get();",
        );
    }

    #[test]
    fn leaves_a_prose_block_whose_only_at_sign_is_an_email_address() {
        assert_rule(
            &ReformatDocblocks,
            "<?php\n/* rule: unknown\n * sample: bounce from xxxxx@yourdomain.com\n */\n$x = 1;",
            "<?php\n/* rule: unknown\n * sample: bounce from xxxxx@yourdomain.com\n */\n$x = 1;",
        );
    }

    #[test]
    fn leaves_a_line_comment() {
        assert_rule(
            &ReformatDocblocks,
            "<?php\n// @var Foo $item\n$item = get();",
            "<?php\n// @var Foo $item\n$item = get();",
        );
    }

    #[test]
    fn leaves_a_var_block_that_also_carries_a_description() {
        assert_rule(
            &ReformatDocblocks,
            "<?php\n/**\n * @var Foo $item\n * the current item\n */\n$item = get();",
            "<?php\n/**\n * @var Foo $item\n * the current item\n */\n$item = get();",
        );
    }

    #[test]
    fn leaves_a_var_block_with_a_second_tag() {
        assert_rule(
            &ReformatDocblocks,
            "<?php\n/**\n * @var Foo $item\n * @deprecated\n */\n$item = get();",
            "<?php\n/**\n * @var Foo $item\n * @deprecated\n */\n$item = get();",
        );
    }

    #[test]
    fn leaves_an_already_collapsed_inline_var_untouched() {
        assert_rule(
            &ReformatDocblocks,
            "<?php\n/** @var Foo $item */\n$item = get();",
            "<?php\n/** @var Foo $item */\n$item = get();",
        );
    }
}
