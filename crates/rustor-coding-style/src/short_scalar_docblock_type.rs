//! Shortens long scalar spellings in `@param`, `@return` and `@var` docblock
//! types: `boolean` to `bool`, `integer` to `int`, `double` to `float`.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::commentwalk::{self, Edit};

/// Each long scalar spelling with its short form.
const SCALAR_ALIASES: [(&str, &str); 3] = [("boolean", "bool"), ("integer", "int"), ("double", "float")];

/// Shortens long scalar type spellings in docblock type tags.
pub struct ShortScalarDocblockType;

impl Rule for ShortScalarDocblockType {
    fn name(&self) -> &'static str {
        "short-scalar-docblock-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut rewritten = false;
        commentwalk::edit(context.arena, root, &mut |comment| {
            let mut changed = false;
            let lines: Vec<String> = comment
                .split('\n')
                .map(|line| {
                    let Some((prefix, type_text, rest)) = split_type_tag(line) else {
                        return line.to_string();
                    };
                    let shortened = shorten_scalar_atoms(type_text);
                    if shortened == type_text {
                        return line.to_string();
                    }
                    changed = true;
                    format!("{prefix}{shortened}{rest}")
                })
                .collect();
            if changed {
                rewritten = true;
                Edit::Rewrite(lines.join("\n"))
            } else {
                Edit::Keep
            }
        });
        rewritten
    }
}

/// Splits a `@param`, `@return` or `@var` line into the tag prefix, the type
/// token after it and the rest of the line.
fn split_type_tag(line: &str) -> Option<(&str, &str, &str)> {
    let mut at = skip_spaces(line, 0);
    if line[at..].starts_with('*') {
        at += 1;
    }
    at = skip_spaces(line, at);
    at = line[at..].starts_with('@').then_some(at + 1)?;
    let tag = ["param", "return", "var"]
        .iter()
        .find(|tag| line[at..].starts_with(**tag))?;
    at += tag.len();
    let type_start = skip_spaces(line, at);
    if type_start == at {
        return None;
    }
    let type_end = line[type_start..]
        .find(is_space)
        .map_or(line.len(), |offset| type_start + offset);
    if type_end == type_start {
        return None;
    }
    Some((&line[..type_start], &line[type_start..type_end], &line[type_end..]))
}

fn skip_spaces(line: &str, from: usize) -> usize {
    line[from..]
        .find(|character: char| !is_space(character))
        .map_or(line.len(), |offset| from + offset)
}

/// The type token with each long scalar atom in its short form. An atom counts
/// only at the start of the token or after a character that is neither a word
/// character nor `\`, and only when it ends at a word boundary.
fn shorten_scalar_atoms(type_text: &str) -> String {
    let mut text = type_text.to_string();
    for (long, short) in SCALAR_ALIASES {
        text = replace_atom(&text, long, short);
    }
    text
}

fn replace_atom(text: &str, long: &str, short: &str) -> String {
    let atom_at = |position: usize| {
        text[position..].starts_with(long) && !text[position + long.len()..].bytes().next().is_some_and(is_word)
    };

    let mut out = String::with_capacity(text.len());
    let mut position = 0;
    if atom_at(0) {
        out.push_str(short);
        position = long.len();
    }
    while let Some(character) = text[position..].chars().next() {
        let after = position + character.len_utf8();
        let anchors = character != '\\' && !(character.is_ascii() && is_word(character as u8));
        if anchors && atom_at(after) {
            out.push(character);
            out.push_str(short);
            position = after + long.len();
        } else {
            out.push(character);
            position = after;
        }
    }
    out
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
    use super::ShortScalarDocblockType;
    use rustor_base::testing::assert_rule;

    #[test]
    fn shortens_boolean_in_a_param_tag() {
        assert_rule(
            &ShortScalarDocblockType,
            r#"<?php
class Service
{
    /**
     * @param boolean $flag
     */
    public function set($flag)
    {
    }
}"#,
            r#"<?php
class Service
{
    /**
     * @param bool $flag
     */
    public function set($flag)
    {
    }
}"#,
        );
    }

    #[test]
    fn shortens_integer_in_a_return_tag() {
        assert_rule(
            &ShortScalarDocblockType,
            r#"<?php
class Service
{
    /**
     * @return integer
     */
    public function count()
    {
    }
}"#,
            r#"<?php
class Service
{
    /**
     * @return int
     */
    public function count()
    {
    }
}"#,
        );
    }

    #[test]
    fn shortens_double_in_a_property_var_tag() {
        assert_rule(
            &ShortScalarDocblockType,
            r#"<?php
class Service
{
    /**
     * @var double
     */
    private $ratio;
}"#,
            r#"<?php
class Service
{
    /**
     * @var float
     */
    private $ratio;
}"#,
        );
    }

    #[test]
    fn shortens_a_scalar_atom_inside_a_union_and_keeps_null() {
        assert_rule(
            &ShortScalarDocblockType,
            r#"<?php
class Service
{
    /**
     * @param boolean|null $flag
     */
    public function set($flag)
    {
    }
}"#,
            r#"<?php
class Service
{
    /**
     * @param bool|null $flag
     */
    public function set($flag)
    {
    }
}"#,
        );
    }

    #[test]
    fn shortens_a_nullable_and_an_array_of_scalars() {
        assert_rule(
            &ShortScalarDocblockType,
            r#"<?php
class Service
{
    /**
     * @param ?integer $id
     * @param boolean[] $flags
     */
    public function set($id, $flags)
    {
    }
}"#,
            r#"<?php
class Service
{
    /**
     * @param ?int $id
     * @param bool[] $flags
     */
    public function set($id, $flags)
    {
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_class_name_that_merely_ends_in_the_word() {
        assert_rule(
            &ShortScalarDocblockType,
            r#"<?php
class Service
{
    /**
     * @param \App\Boolean $value
     * @return MyInteger
     */
    public function set($value)
    {
    }
}"#,
            r#"<?php
class Service
{
    /**
     * @param \App\Boolean $value
     * @return MyInteger
     */
    public function set($value)
    {
    }
}"#,
        );
    }

    #[test]
    fn leaves_the_word_in_a_description_alone() {
        assert_rule(
            &ShortScalarDocblockType,
            r#"<?php
class Service
{
    /**
     * @param bool $flag whether the boolean guard is on
     */
    public function set($flag)
    {
    }
}"#,
            r#"<?php
class Service
{
    /**
     * @param bool $flag whether the boolean guard is on
     */
    public function set($flag)
    {
    }
}"#,
        );
    }
}
