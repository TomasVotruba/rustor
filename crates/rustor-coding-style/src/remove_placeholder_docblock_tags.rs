//! Cleans up the `@param` and `@return` placeholders an IDE generates: a
//! `[type]` or `[Array]` in place of a type, a `[description]` in place of a
//! description, and a bare tag with nothing after it. A line followed by
//! continuation text is never removed; an emptied docblock goes whole.

use php_parser::ast::Node;
use php_parser::token::TokenId;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::commentwalk::{self, Edit};
use rustor_base::rule::internal::docblock;

/// Removes or repairs placeholder `@param` and `@return` tags.
pub struct RemovePlaceholderDocblockTags;

impl Rule for RemovePlaceholderDocblockTags {
    fn name(&self) -> &'static str {
        "remove-placeholder-docblock-tags"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        commentwalk::edit_with_id(context.arena, root, &mut |id, comment| {
            let edit = clean_placeholders(id, comment);
            changed |= !matches!(edit, Edit::Keep);
            edit
        });
        changed
    }
}

/// The type a bracketed placeholder, lowercased, stands for.
fn placeholder_type(placeholder: &str) -> Option<&'static str> {
    Some(match placeholder {
        "[type]" | "[mixed]" => "mixed",
        "[array]" => "array",
        "[string]" => "string",
        "[int]" => "int",
        "[bool]" => "bool",
        "[float]" => "float",
        "[object]" => "object",
        "[callable]" => "callable",
        _ => return None,
    })
}

const DESCRIPTION_PLACEHOLDER: &str = "[description]";

/// Rewrites the placeholder tag lines of one docblock, removing it when nothing
/// is left.
fn clean_placeholders(id: TokenId, comment: &str) -> Edit {
    if id != TokenId::T_DOC_COMMENT {
        return Edit::Keep;
    }

    let lines: Vec<&str> = comment.split('\n').collect();
    let mut kept: Vec<String> = Vec::with_capacity(lines.len());
    let mut changed = false;

    for (index, line) in lines.iter().enumerate() {
        let Some((fixed, remove)) = fix_tag_line(line, has_continuation(&lines, index)) else {
            kept.push((*line).to_string());
            continue;
        };

        changed = true;
        // a single-line docblock keeps its delimiters, to be removed as empty below
        if !remove || line.contains("/**") || line.contains("*/") {
            kept.push(fixed);
        }
    }

    if !changed {
        return Edit::Keep;
    }

    let new_value = docblock::tidy(&kept.join("\n"));
    if docblock::is_empty(&new_value) {
        return Edit::Remove;
    }
    Edit::Rewrite(new_value)
}

fn is_space(character: u8) -> bool {
    matches!(character, b' ' | b'\t' | b'\n' | b'\r' | 0x0c)
}

fn skip_spaces(bytes: &[u8], mut index: usize) -> usize {
    while index < bytes.len() && is_space(bytes[index]) {
        index += 1;
    }
    index
}

/// A `@param`/`@return` line split into the prefix up to the tag, the tag, the
/// text after it and a single-line docblock's closing `*/`.
fn split_tag_line(line: &str) -> Option<(&str, &str, &str, &str)> {
    let bytes = line.as_bytes();
    let mut index = skip_spaces(bytes, 0);
    if line[index..].starts_with("/**") {
        index += 3;
    } else if line[index..].starts_with('*') {
        index += 1;
    }
    index = skip_spaces(bytes, index);
    let prefix = &line[..index];
    let after_at = line[index..].strip_prefix('@')?;
    let tag = ["param", "return"].into_iter().find(|tag| after_at.starts_with(tag))?;
    let rest_start = index + 1 + tag.len();
    if bytes
        .get(rest_start)
        .is_some_and(|&character| character.is_ascii_alphanumeric() || character == b'_')
    {
        return None;
    }

    let rest = &line[rest_start..];
    for (split, _) in rest.char_indices().chain(std::iter::once((rest.len(), ' '))) {
        let tail = &rest[split..];
        let tail_bytes = tail.as_bytes();
        let closer_start = skip_spaces(tail_bytes, 0);
        if tail[closer_start..].starts_with("*/") && skip_spaces(tail_bytes, closer_start + 2) == tail.len() {
            return Some((prefix, tag, &rest[..split], &tail[..closer_start + 2]));
        }
        if closer_start == tail.len() {
            return Some((prefix, tag, &rest[..split], ""));
        }
    }
    None
}

/// The repaired line and whether the tag goes instead, or none when the line
/// holds no placeholder. A line followed by continuation text is never removed.
fn fix_tag_line(line: &str, continued: bool) -> Option<(String, bool)> {
    let (prefix, tag, raw_rest, closer) = split_tag_line(line)?;

    let fields: Vec<&str> = raw_rest.split_whitespace().collect();
    let Some(first) = fields.first() else {
        if continued {
            return None;
        }
        return Some((emptied_line(prefix, closer), true));
    };

    // a typeless `@param $name` is left to remove-redundant-tags
    let real_type = placeholder_type(&first.to_lowercase())?;

    let mut tail = &fields[1..];
    if tag == "param" && tail.first().is_some_and(|field| is_variable(field)) {
        tail = &tail[1..];
    }

    let mut description = tail.join(" ");
    if description.eq_ignore_ascii_case(DESCRIPTION_PLACEHOLDER) {
        description.clear();
    }

    if real_type == "mixed" && description.is_empty() && !continued {
        return Some((emptied_line(prefix, closer), true));
    }

    let text = raw_rest.replacen(first, real_type, 1);
    let text = strip_description_placeholder(&text);
    Some((format!("{prefix}@{tag}{text}{closer}"), false))
}

/// The text without a trailing `[description]` and the whitespace around it.
fn strip_description_placeholder(text: &str) -> &str {
    let bytes = text.as_bytes();
    let mut end = bytes.len();
    while end > 0 && is_space(bytes[end - 1]) {
        end -= 1;
    }
    let Some(start) = end.checked_sub(DESCRIPTION_PLACEHOLDER.len()) else {
        return text;
    };
    if !text.is_char_boundary(start) || !text[start..end].eq_ignore_ascii_case(DESCRIPTION_PLACEHOLDER) {
        return text;
    }
    let mut cut = start;
    while cut > 0 && is_space(bytes[cut - 1]) {
        cut -= 1;
    }
    &text[..cut]
}

/// Only a single-line docblock's delimiters, so it reads empty once the tag goes.
fn emptied_line(prefix: &str, closer: &str) -> String {
    format!("{}{closer}", prefix.trim_end_matches(' '))
}

/// Whether a field is a parameter variable: `$x`, `&$x` or `...$x`.
fn is_variable(field: &str) -> bool {
    let field = field.strip_prefix('&').unwrap_or(field);
    let field = field.strip_prefix("...").unwrap_or(field);
    field.starts_with('$')
}

/// Whether the line after index carries text that is not a new tag.
fn has_continuation(lines: &[&str], index: usize) -> bool {
    let Some(next) = lines.get(index + 1) else {
        return false;
    };
    let next = next.trim();
    let next = next.strip_suffix("*/").unwrap_or(next);
    let next = next.trim().trim_start_matches('*').trim();
    !next.is_empty() && !next.starts_with('@')
}

#[cfg(test)]
mod tests {
    use super::RemovePlaceholderDocblockTags;
    use rustor_base::testing::assert_rule;

    #[test]
    fn removes_a_placeholder_param_without_description() {
        assert_rule(
            &RemovePlaceholderDocblockTags,
            "<?php\n/**\n * Loads the rows\n * @param [type] $id\n */\nfunction load($id) {}",
            "<?php\n/**\n * Loads the rows\n */\nfunction load($id) {}",
        );
    }

    #[test]
    fn removes_a_placeholder_return_without_description() {
        assert_rule(
            &RemovePlaceholderDocblockTags,
            "<?php\n/**\n * Loads the rows\n * @return [type]\n */\nfunction load() {}",
            "<?php\n/**\n * Loads the rows\n */\nfunction load() {}",
        );
    }

    #[test]
    fn removes_a_placeholder_param_and_return_with_description_placeholders() {
        assert_rule(
            &RemovePlaceholderDocblockTags,
            "<?php\n/**\n * Loads the rows\n * @param  [type] $id [description]\n * @return [type]     [description]\n */\nfunction load($id) {}",
            "<?php\n/**\n * Loads the rows\n */\nfunction load($id) {}",
        );
    }

    #[test]
    fn removes_bare_param_and_return_tags() {
        assert_rule(
            &RemovePlaceholderDocblockTags,
            "<?php\n/**\n * Loads the rows\n * @param\n * @return\n */\nfunction load($id) {}",
            "<?php\n/**\n * Loads the rows\n */\nfunction load($id) {}",
        );
    }

    #[test]
    fn removes_the_whole_docblock_once_it_is_empty() {
        assert_rule(
            &RemovePlaceholderDocblockTags,
            "<?php\nclass A\n{\n    /**\n     * @param [type] $id\n     *\n     * @return [type]\n     */\n    public function load($id) {}\n}",
            "<?php\nclass A\n{\n    public function load($id) {}\n}",
        );
    }

    #[test]
    fn removes_a_single_line_placeholder_docblock() {
        assert_rule(
            &RemovePlaceholderDocblockTags,
            "<?php\nclass A\n{\n    /** @return [type] */\n    public function load() {}\n}",
            "<?php\nclass A\n{\n    public function load() {}\n}",
        );
    }

    #[test]
    fn turns_a_placeholder_param_with_description_into_mixed() {
        assert_rule(
            &RemovePlaceholderDocblockTags,
            "<?php\n/**\n * @param [type] $id the row id\n */\nfunction load($id) {}",
            "<?php\n/**\n * @param mixed $id the row id\n */\nfunction load($id) {}",
        );
    }

    #[test]
    fn turns_a_placeholder_return_with_description_into_mixed() {
        assert_rule(
            &RemovePlaceholderDocblockTags,
            "<?php\n/**\n * @return [type] the loaded row\n */\nfunction load() {}",
            "<?php\n/**\n * @return mixed the loaded row\n */\nfunction load() {}",
        );
    }

    #[test]
    fn turns_a_bracketed_array_return_into_array() {
        assert_rule(
            &RemovePlaceholderDocblockTags,
            "<?php\n/**\n * @return [Array] all folders\n */\nfunction folders() {}",
            "<?php\n/**\n * @return array all folders\n */\nfunction folders() {}",
        );
    }

    #[test]
    fn turns_a_bracketed_array_param_into_array_and_drops_the_description_placeholder() {
        assert_rule(
            &RemovePlaceholderDocblockTags,
            "<?php\n/**\n * @param [Array] $rows [description]\n */\nfunction save($rows) {}",
            "<?php\n/**\n * @param array $rows\n */\nfunction save($rows) {}",
        );
    }

    #[test]
    fn keeps_a_placeholder_param_followed_by_continuation_text() {
        assert_rule(
            &RemovePlaceholderDocblockTags,
            "<?php\n/**\n * @param [type] $id\n *        the row id\n */\nfunction load($id) {}",
            "<?php\n/**\n * @param mixed $id\n *        the row id\n */\nfunction load($id) {}",
        );
    }

    #[test]
    fn keeps_a_bare_param_followed_by_continuation_text() {
        assert_rule(
            &RemovePlaceholderDocblockTags,
            "<?php\n/**\n * @param\n *        the row id\n */\nfunction load($id) {}",
            "<?php\n/**\n * @param\n *        the row id\n */\nfunction load($id) {}",
        );
    }

    #[test]
    fn leaves_a_typeless_param_to_remove_redundant_tags() {
        assert_rule(
            &RemovePlaceholderDocblockTags,
            "<?php\n/**\n * @param $id\n */\nfunction load($id) {}",
            "<?php\n/**\n * @param $id\n */\nfunction load($id) {}",
        );
    }

    #[test]
    fn leaves_real_types_alone() {
        assert_rule(
            &RemovePlaceholderDocblockTags,
            "<?php\n/**\n * @param int $id\n * @return string[]\n */\nfunction load($id) {}",
            "<?php\n/**\n * @param int $id\n * @return string[]\n */\nfunction load($id) {}",
        );
    }

    #[test]
    fn leaves_a_plain_block_comment_alone() {
        assert_rule(
            &RemovePlaceholderDocblockTags,
            "<?php\n/*\n * @return [type]\n */\nfunction load() {}",
            "<?php\n/*\n * @return [type]\n */\nfunction load() {}",
        );
    }
}
