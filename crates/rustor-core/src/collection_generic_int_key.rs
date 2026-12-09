//! Rewrites a Doctrine collection generic whose key type is `mixed` or missing to
//! an `int` key in `@param`, `@return` and `@var` tags: `ArrayCollection<mixed, User>`
//! and `ArrayCollection<, User>` both become `ArrayCollection<int, User>`.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::commentwalk::{self, Edit};

const NAMESPACES: [&str; 2] = ["Doctrine\\Common\\Collections\\", "Doctrine\\ORM\\"];

const COLLECTIONS: [&str; 5] = [
    "Collection",
    "ArrayCollection",
    "PersistentCollection",
    "Selectable",
    "ReadableCollection",
];

/// Rewrites a mixed or missing Doctrine collection key type to int.
pub struct CollectionGenericIntKey;

impl Rule for CollectionGenericIntKey {
    fn name(&self) -> &'static str {
        "collection-generic-int-key"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        commentwalk::edit(context.arena, root, &mut |comment| {
            let edit = fix_type_tags(comment);
            changed |= !matches!(edit, Edit::Keep);
            edit
        });
        changed
    }
}

/// Rewrites the recognised type tags of one comment, line by line.
fn fix_type_tags(comment: &str) -> Edit {
    let mut lines: Vec<String> = comment.split('\n').map(str::to_string).collect();
    let mut changed = false;

    for line in &mut lines {
        let Some((prefix, rest)) = split_type_tag(line) else {
            continue;
        };
        let type_length = type_text_length(rest);
        let type_text = &rest[..type_length];
        let fixed = fix_collection_keys(type_text);
        if fixed == type_text {
            continue;
        }
        *line = format!("{prefix}{fixed}{}", &rest[type_length..]);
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

/// Splits a `@param`, `@return` or `@var` line into the tag prefix, up to the
/// whitespace after the tag, and the rest starting with the type.
fn split_type_tag(line: &str) -> Option<(&str, &str)> {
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
    let prefix_length = line.len() - after_space.len();
    Some((&line[..prefix_length], after_space))
}

/// The length of the type opening the text, up to the first space or tab
/// outside any bracket pair.
fn type_text_length(text: &str) -> usize {
    let mut depth = 0;
    for (index, character) in text.char_indices() {
        match character {
            '<' | '(' | '[' | '{' => depth += 1,
            '>' | ')' | ']' | '}' => {
                if depth > 0 {
                    depth -= 1;
                }
            }
            ' ' | '\t' if depth == 0 => return index,
            _ => {}
        }
    }
    text.len()
}

/// Rewrites every mixed or empty collection key to int, until stable, since a
/// match consumes the separator a nested collection would anchor on.
fn fix_collection_keys(type_text: &str) -> String {
    let mut current = type_text.to_string();
    loop {
        let fixed = replace_mixed_keys(&current);
        if fixed == current {
            return fixed;
        }
        current = fixed;
    }
}

/// One pass of leftmost, non-overlapping replacements of a collection name
/// opening a generic with a `mixed` or empty first argument.
fn replace_mixed_keys(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    let mut start = 0;
    while start < bytes.len() {
        let found = if start == 0 {
            match_collection_generic(text, 0).map(|(name_end, end)| (0, name_end, end))
        } else {
            None
        }
        .or_else(|| {
            let anchor = bytes[start];
            if anchor == b'\\' || anchor == b'_' || anchor.is_ascii_alphanumeric() {
                return None;
            }
            let name_start = start + text[start..].chars().next()?.len_utf8();
            match_collection_generic(text, name_start).map(|(name_end, end)| (name_start, name_end, end))
        });

        match found {
            Some((name_start, name_end, end)) => {
                out.push_str(&text[copied..name_start]);
                out.push_str(&text[name_start..name_end]);
                out.push_str("<int, ");
                copied = end;
                start = end;
            }
            None => start += text[start..].chars().next().map_or(1, char::len_utf8),
        }
    }
    out.push_str(&text[copied..]);
    out
}

/// Matches `\?(Namespace\)?Name\s*<\s*(mixed\s*)?,\s*` at start, returning the
/// end of the name and the end of the match.
fn match_collection_generic(text: &str, start: usize) -> Option<(usize, usize)> {
    let mut rest = &text[start..];
    rest = rest.strip_prefix('\\').unwrap_or(rest);
    if let Some(after) = NAMESPACES.iter().find_map(|namespace| rest.strip_prefix(namespace)) {
        rest = after;
    }
    rest = COLLECTIONS.iter().find_map(|name| rest.strip_prefix(name))?;
    let name_end = text.len() - rest.len();

    rest = rest.trim_start_matches(is_regex_space).strip_prefix('<')?;
    rest = rest.trim_start_matches(is_regex_space);
    let after_comma = match rest.strip_prefix(',') {
        Some(after) => after,
        None => rest
            .strip_prefix("mixed")?
            .trim_start_matches(is_regex_space)
            .strip_prefix(',')?,
    };
    let end = text.len() - after_comma.trim_start_matches(is_regex_space).len();
    Some((name_end, end))
}

#[cfg(test)]
mod tests {
    use super::CollectionGenericIntKey;
    use rustor_base::testing::assert_rule;

    #[test]
    fn rewrites_a_mixed_key_in_a_property_var_tag() {
        assert_rule(
            &CollectionGenericIntKey,
            r#"<?php
class Service
{
    /**
     * @var ArrayCollection<mixed, User>
     */
    private $users;
}"#,
            r#"<?php
class Service
{
    /**
     * @var ArrayCollection<int, User>
     */
    private $users;
}"#,
        );
    }

    #[test]
    fn rewrites_an_empty_key_with_and_without_a_space() {
        assert_rule(
            &CollectionGenericIntKey,
            r#"<?php
class Service
{
    /**
     * @param Collection<, User> $users
     * @return Collection<,User>
     */
    public function filter($users)
    {
    }
}"#,
            r#"<?php
class Service
{
    /**
     * @param Collection<int, User> $users
     * @return Collection<int, User>
     */
    public function filter($users)
    {
    }
}"#,
        );
    }

    #[test]
    fn rewrites_a_fully_qualified_collection() {
        assert_rule(
            &CollectionGenericIntKey,
            r#"<?php
class Service
{
    /**
     * @return \Doctrine\Common\Collections\ArrayCollection<mixed, User>
     */
    public function users()
    {
    }
}"#,
            r#"<?php
class Service
{
    /**
     * @return \Doctrine\Common\Collections\ArrayCollection<int, User>
     */
    public function users()
    {
    }
}"#,
        );
    }

    #[test]
    fn rewrites_inside_a_union_and_a_nullable() {
        assert_rule(
            &CollectionGenericIntKey,
            r#"<?php
class Service
{
    /**
     * @param ArrayCollection<mixed, User>|User|null $users
     * @param ?PersistentCollection<mixed, Role> $roles
     */
    public function set($users, $roles)
    {
    }
}"#,
            r#"<?php
class Service
{
    /**
     * @param ArrayCollection<int, User>|User|null $users
     * @param ?PersistentCollection<int, Role> $roles
     */
    public function set($users, $roles)
    {
    }
}"#,
        );
    }

    #[test]
    fn rewrites_selectable_and_readable_collection() {
        assert_rule(
            &CollectionGenericIntKey,
            r#"<?php
class Service
{
    /**
     * @param Selectable<mixed, User> $users
     * @return ReadableCollection<mixed, User>
     */
    public function match($users)
    {
    }
}"#,
            r#"<?php
class Service
{
    /**
     * @param Selectable<int, User> $users
     * @return ReadableCollection<int, User>
     */
    public function match($users)
    {
    }
}"#,
        );
    }

    #[test]
    fn leaves_concrete_keys_and_a_single_argument_alone() {
        let source = r#"<?php
class Service
{
    /**
     * @param Collection<string, User> $byName
     * @param Collection<int, User> $byId
     * @param Collection<array-key, User> $any
     * @return Collection<User>
     */
    public function set($byName, $byId, $any)
    {
    }
}"#;
        assert_rule(&CollectionGenericIntKey, source, source);
    }

    #[test]
    fn leaves_a_same_named_class_from_another_namespace_alone() {
        let source = r#"<?php
class Service
{
    /**
     * @var \App\Collection<mixed, User>
     */
    private $users;
}"#;
        assert_rule(&CollectionGenericIntKey, source, source);
    }

    #[test]
    fn leaves_the_description_alone() {
        let source = r#"<?php
class Service
{
    /**
     * @param Collection<int, User> $users unlike Collection<mixed, User>
     */
    public function set($users)
    {
    }
}"#;
        assert_rule(&CollectionGenericIntKey, source, source);
    }
}
