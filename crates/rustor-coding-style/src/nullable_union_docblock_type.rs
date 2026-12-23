//! Rewrites a `?` nullable prefix on a top-level union in a `@param`, `@return`
//! or `@var` tag to an explicit `|null` member: `?string|int` becomes
//! `string|int|null`. A union already listing `null` only loses its `?`.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::commentwalk::{self, Edit};

/// Rewrites a nullable-prefixed union docblock type to an explicit null member.
pub struct NullableUnionDocblockType;

impl Rule for NullableUnionDocblockType {
    fn name(&self) -> &'static str {
        "nullable-union-docblock-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        commentwalk::edit(context.arena, root, &mut |comment| {
            let edit = fix_nullable_unions(comment);
            changed |= !matches!(edit, Edit::Keep);
            edit
        });
        changed
    }
}

/// Rewrites the recognised type tags of one comment, line by line.
fn fix_nullable_unions(comment: &str) -> Edit {
    let mut lines: Vec<String> = comment.split('\n').map(str::to_string).collect();
    let mut changed = false;

    for line in &mut lines {
        let Some((prefix, rest)) = split_nullable_type_tag(line) else {
            continue;
        };
        let Some(type_length) = type_token_length(rest) else {
            continue;
        };

        let mut type_text = rest[..type_length].to_string();
        let members = split_top_level_union(&type_text);
        if members.len() < 2 {
            continue;
        }
        if !members.iter().any(|member| member.trim().eq_ignore_ascii_case("null")) {
            type_text.push_str("|null");
        }

        *line = format!("{prefix}{type_text}{}", &rest[type_length..]);
        changed = true;
    }

    if changed {
        Edit::Rewrite(lines.join("\n"))
    } else {
        Edit::Keep
    }
}

/// Whether a character matches Go's regexp `\s`.
fn is_regex_space(character: char) -> bool {
    matches!(character, '\t' | '\n' | '\x0c' | '\r' | ' ')
}

/// Splits a `@param`, `@return` or `@var` line whose type starts with `?` into
/// the tag prefix and everything after the `?`.
fn split_nullable_type_tag(line: &str) -> Option<(&str, &str)> {
    let mut rest = line.trim_start_matches(is_regex_space);
    rest = rest.strip_prefix('*').unwrap_or(rest);
    rest = rest.trim_start_matches(is_regex_space).strip_prefix('@')?;
    rest = ["param", "return", "var"]
        .iter()
        .find_map(|tag| rest.strip_prefix(tag))?;
    let after_space = rest.trim_start_matches(is_regex_space);
    if after_space.len() == rest.len() {
        return None;
    }
    let prefix = &line[..line.len() - after_space.len()];
    Some((prefix, after_space.strip_prefix('?')?))
}

/// The length of the type at the start of the text, up to the first whitespace
/// outside any bracket, or none for an empty or unbalanced type.
fn type_token_length(text: &str) -> Option<usize> {
    let mut depth = 0;
    for (index, character) in text.char_indices() {
        match character {
            '<' | '{' | '(' | '[' => depth += 1,
            '>' | '}' | ')' | ']' => {
                depth -= 1;
                if depth < 0 {
                    return None;
                }
            }
            ' ' | '\t' | '\r' if depth == 0 => return (index > 0).then_some(index),
            _ => {}
        }
    }
    (depth == 0 && !text.is_empty()).then_some(text.len())
}

/// Splits a type on the `|` separators outside any bracket.
fn split_top_level_union(type_text: &str) -> Vec<&str> {
    let mut members = Vec::new();
    let mut depth = 0;
    let mut start = 0;
    for (index, character) in type_text.char_indices() {
        match character {
            '<' | '{' | '(' | '[' => depth += 1,
            '>' | '}' | ')' | ']' => depth -= 1,
            '|' if depth == 0 => {
                members.push(&type_text[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    members.push(&type_text[start..]);
    members
}

#[cfg(test)]
mod tests {
    use super::NullableUnionDocblockType;
    use rustor_base::testing::assert_rule;

    #[test]
    fn rewrites_a_nullable_union_in_a_param_tag() {
        assert_rule(
            &NullableUnionDocblockType,
            r#"<?php
class Service
{
    /**
     * @param ?string|int $contact_id
     */
    public function set($contact_id)
    {
    }
}"#,
            r#"<?php
class Service
{
    /**
     * @param string|int|null $contact_id
     */
    public function set($contact_id)
    {
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_shape_with_spaces_as_one_type() {
        assert_rule(
            &NullableUnionDocblockType,
            r#"<?php
class Service
{
    /**
     * @param ?string|bool|array{a: bool} $value
     */
    public function set($value)
    {
    }
}"#,
            r#"<?php
class Service
{
    /**
     * @param string|bool|array{a: bool}|null $value
     */
    public function set($value)
    {
    }
}"#,
        );
    }

    #[test]
    fn rewrites_a_nullable_union_in_a_return_tag() {
        assert_rule(
            &NullableUnionDocblockType,
            r#"<?php
class Service
{
    /**
     * @return ?Foo|Bar
     */
    public function find()
    {
    }
}"#,
            r#"<?php
class Service
{
    /**
     * @return Foo|Bar|null
     */
    public function find()
    {
    }
}"#,
        );
    }

    #[test]
    fn rewrites_a_nullable_union_in_a_var_tag_and_keeps_the_description() {
        assert_rule(
            &NullableUnionDocblockType,
            r#"<?php
class Service
{
    /**
     * @var ?int|float $ratio the current ratio
     */
    public function set($ratio)
    {
    }
}"#,
            r#"<?php
class Service
{
    /**
     * @var int|float|null $ratio the current ratio
     */
    public function set($ratio)
    {
    }
}"#,
        );
    }

    #[test]
    fn drops_only_the_prefix_when_null_is_already_listed() {
        assert_rule(
            &NullableUnionDocblockType,
            r#"<?php
class Service
{
    /**
     * @param ?string|null|int $value
     */
    public function set($value)
    {
    }
}"#,
            r#"<?php
class Service
{
    /**
     * @param string|null|int $value
     */
    public function set($value)
    {
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_plain_nullable_type() {
        let source = r#"<?php
class Service
{
    /**
     * @param ?string $value
     */
    public function set($value)
    {
    }
}"#;
        assert_rule(&NullableUnionDocblockType, source, source);
    }

    #[test]
    fn leaves_a_union_nested_inside_a_generic() {
        let source = r#"<?php
class Service
{
    /**
     * @param ?array<int|string, Foo|Bar> $value
     */
    public function set($value)
    {
    }
}"#;
        assert_rule(&NullableUnionDocblockType, source, source);
    }

    #[test]
    fn leaves_a_union_without_the_nullable_prefix() {
        let source = r#"<?php
class Service
{
    /**
     * @param string|int|null $value
     */
    public function set($value)
    {
    }
}"#;
        assert_rule(&NullableUnionDocblockType, source, source);
    }
}
