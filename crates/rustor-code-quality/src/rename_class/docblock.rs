//! Renames classes in docblock types, and in the class strings of the Doctrine
//! relation and JMS type annotations Rector rewrites.

use std::collections::HashSet;

use php_parser::ast::{Arena, Node};

use super::RenameClass;
use rustor_base::rule::internal::commentwalk::{self, Edit};
use rustor_base::rule::internal::docclass::{self, Imports};

/// Tags whose value opens with a type, longer spellings first.
const TYPE_TAGS: &[&str] = &[
    "var",
    "param",
    "return",
    "throws",
    "property-read",
    "property-write",
    "property",
];

impl RenameClass {
    pub(super) fn rename_docblocks<'a>(
        &self,
        arena: &'a Arena,
        root: &mut Node<'a>,
        renamed_old: &mut HashSet<String>,
    ) {
        let imports = docclass::collect(root);
        commentwalk::edit(arena, root, &mut |comment| {
            if !comment.starts_with("/**") {
                return Edit::Keep;
            }
            match self.rename_docblock(comment, &imports, renamed_old) {
                Some(renamed) => Edit::Rewrite(renamed),
                None => Edit::Keep,
            }
        });
    }

    fn rename_docblock(&self, docblock: &str, imports: &Imports, renamed_old: &mut HashSet<String>) -> Option<String> {
        let mut lines: Vec<String> = docblock.split('\n').map(str::to_string).collect();
        let mut changed = false;
        for line in &mut lines {
            if let Some(renamed) = self.rename_tag_type(line, imports, renamed_old) {
                *line = renamed;
                changed = true;
                continue;
            }
            if let Some(renamed) = self.rename_annotation(line, imports, renamed_old) {
                *line = renamed;
                changed = true;
            }
        }
        changed.then(|| lines.join("\n"))
    }

    /// Renames the classes in the type a tag line opens with.
    fn rename_tag_type(&self, line: &str, imports: &Imports, renamed_old: &mut HashSet<String>) -> Option<String> {
        let prefix_end = template_tag_prefix(line).or_else(|| type_tag_prefix(line))?;
        let (prefix, rest) = line.split_at(prefix_end);
        let type_end = type_length(rest);
        let renamed_type =
            self.rename_type_names(&rest[..type_end], &|name| imports.resolve(name), renamed_old, "\\")?;
        Some(format!("{prefix}{renamed_type}{}", &rest[type_end..]))
    }

    /// Renames every configured class named in a type, writing the new name
    /// with the given leading separator. Quoted literals, shape keys, constant
    /// fetches and variables are left alone.
    fn rename_type_names(
        &self,
        type_text: &str,
        resolve: &dyn Fn(&str) -> Option<String>,
        renamed_old: &mut HashSet<String>,
        new_prefix: &str,
    ) -> Option<String> {
        let mut renamed = String::new();
        let mut changed = false;
        let mut last = 0;
        for (start, end) in class_name_matches(type_text) {
            if !is_type_name(type_text, start, end) {
                continue;
            }
            let Some(resolved) = resolve(&type_text[start..end]) else {
                continue;
            };
            let Some(new_class) = self.new_by_old.get(&resolved.to_lowercase()) else {
                continue;
            };
            renamed_old.insert(resolved.to_lowercase());
            renamed.push_str(&type_text[last..start]);
            renamed.push_str(new_prefix);
            renamed.push_str(new_class);
            last = end;
            changed = true;
        }
        if !changed {
            return None;
        }
        renamed.push_str(&type_text[last..]);
        Some(renamed)
    }

    /// Renames the class strings of the annotations Rector reads them from: a
    /// Doctrine relation's target and a JMS serializer type.
    fn rename_annotation(&self, line: &str, imports: &Imports, renamed_old: &mut HashSet<String>) -> Option<String> {
        let (name_start, name_end, match_end) = find_annotation(line)?;
        let annotation = imports.resolve(&line[name_start..name_end])?;

        let (head, arguments) = line.split_at(match_end);
        let lowered = annotation.to_lowercase();
        match lowered.as_str() {
            "jms\\serializer\\annotation\\type" => {
                let renamed = replace_quoted(arguments, &mut |quoted| {
                    let inner =
                        self.rename_type_names(&quoted[1..quoted.len() - 1], &fully_qualified_only, renamed_old, "")?;
                    Some(format!("\"{inner}\""))
                })?;
                Some(format!("{head}{renamed}"))
            }
            "doctrine\\orm\\mapping\\onetomany"
            | "doctrine\\orm\\mapping\\manytomany"
            | "doctrine\\orm\\mapping\\embedded" => {
                let target_key = if lowered.ends_with("embedded") {
                    "class"
                } else {
                    "targetEntity"
                };
                let renamed = replace_relation_targets(arguments, &mut |key, assign, target| {
                    if key != target_key {
                        return None;
                    }
                    let target = resolve_target(target, imports)?;
                    let new_class = self.new_by_old.get(&target.to_lowercase())?;
                    renamed_old.insert(target.to_lowercase());
                    Some(format!("{key}{assign}\"{new_class}\""))
                })?;
                Some(format!("{head}{renamed}"))
            }
            _ => self.rename_qualified_strings(head, arguments, renamed_old),
        }
    }

    /// Renames an annotation's quoted string that spells a configured class in
    /// full, such as a `callback={"Old\Class", "method"}`.
    fn rename_qualified_strings(
        &self,
        head: &str,
        arguments: &str,
        renamed_old: &mut HashSet<String>,
    ) -> Option<String> {
        let renamed = replace_quoted(arguments, &mut |quoted| {
            let inner = &quoted[1..quoted.len() - 1];
            let inner = inner.strip_prefix('\\').unwrap_or(inner);
            if !inner.contains('\\') {
                return None;
            }
            let new_class = self.new_by_old.get(&inner.to_lowercase())?;
            renamed_old.insert(inner.to_lowercase());
            Some(format!("\"{new_class}\""))
        })?;
        Some(format!("{head}{renamed}"))
    }
}

/// Resolves a class name written in full, as a JMS type spells it.
fn fully_qualified_only(name: &str) -> Option<String> {
    Some(name.strip_prefix('\\').unwrap_or(name).to_string())
}

/// Resolves a Doctrine relation target: a qualified name as written, a short
/// one through the file's imports and namespace.
fn resolve_target(target: &str, imports: &Imports) -> Option<String> {
    if target.contains('\\') {
        return Some(target.strip_prefix('\\').unwrap_or(target).to_string());
    }
    imports.resolve(target)
}

/// Whether the byte is in RE2's `\s`.
fn is_space(character: u8) -> bool {
    matches!(character, b' ' | b'\t' | b'\n' | b'\r' | 0x0c)
}

fn is_word_start(character: u8) -> bool {
    character.is_ascii_alphabetic() || character == b'_'
}

fn is_word(character: u8) -> bool {
    character.is_ascii_alphanumeric() || character == b'_'
}

fn skip_spaces(bytes: &[u8], mut index: usize) -> usize {
    while index < bytes.len() && is_space(bytes[index]) {
        index += 1;
    }
    index
}

fn skip_word(bytes: &[u8], mut index: usize) -> usize {
    while index < bytes.len() && is_word(bytes[index]) {
        index += 1;
    }
    index
}

/// The end of `^\s*(?:/\*\*)?\s*\*?\s*@(?:phpstan-|psalm-)?`.
fn tag_name_start(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut index = skip_spaces(bytes, 0);
    if line[index..].starts_with("/**") {
        index += 3;
    }
    index = skip_spaces(bytes, index);
    if bytes.get(index) == Some(&b'*') {
        index += 1;
    }
    index = skip_spaces(bytes, index);
    if bytes.get(index) != Some(&b'@') {
        return None;
    }
    index += 1;
    for vendor in ["phpstan-", "psalm-"] {
        if line[index..].starts_with(vendor) {
            return Some(index + vendor.len());
        }
    }
    Some(index)
}

/// The length of a type tag up to its type, as `@var `.
fn type_tag_prefix(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    let start = tag_name_start(line)?;
    TYPE_TAGS.iter().find_map(|tag| {
        if !line[start..].starts_with(tag) {
            return None;
        }
        let end = skip_spaces(bytes, start + tag.len());
        (end > start + tag.len()).then_some(end)
    })
}

/// The length of a template tag up to its bound, as `@template T of `.
fn template_tag_prefix(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut index = tag_name_start(line)?;
    if !line[index..].starts_with("template") {
        return None;
    }
    index += "template".len();
    for variance in ["-covariant", "-contravariant"] {
        if line[index..].starts_with(variance) {
            index += variance.len();
            break;
        }
    }
    let after_tag = skip_spaces(bytes, index);
    if after_tag == index || !bytes.get(after_tag).copied().is_some_and(is_word_start) {
        return None;
    }
    let after_name = skip_word(bytes, after_tag);
    let keyword = skip_spaces(bytes, after_name);
    if keyword == after_name || !(line[keyword..].starts_with("of") || line[keyword..].starts_with("as")) {
        return None;
    }
    let end = skip_spaces(bytes, keyword + 2);
    (end > keyword + 2).then_some(end)
}

/// Measures the type at the start of text: it runs to the first whitespace
/// outside brackets, or the docblock's closing `*/`.
fn type_length(text: &str) -> usize {
    let bytes = text.as_bytes();
    let mut depth = 0;
    for (index, &character) in bytes.iter().enumerate() {
        match character {
            b'<' | b'{' | b'(' | b'[' => depth += 1,
            b'>' | b'}' | b')' | b']' => depth -= 1,
            b' ' | b'\t' | b'\r' if depth <= 0 => return index,
            b'*' if depth <= 0 && text[index..].starts_with("*/") => return index,
            _ => {}
        }
    }
    text.len()
}

/// The end of a `\\?[A-Za-z_][A-Za-z0-9_]*(?:\\[A-Za-z_][A-Za-z0-9_]*)*` match
/// starting at index.
fn class_name_end(bytes: &[u8], index: usize) -> Option<usize> {
    let mut end = index;
    if bytes.get(end) == Some(&b'\\') {
        end += 1;
    }
    if !bytes.get(end).copied().is_some_and(is_word_start) {
        return None;
    }
    end = skip_word(bytes, end);
    while bytes.get(end) == Some(&b'\\') && bytes.get(end + 1).copied().is_some_and(is_word_start) {
        end = skip_word(bytes, end + 1);
    }
    Some(end)
}

/// Every class-name-shaped word of a type, as start and end offsets.
fn class_name_matches(text: &str) -> Vec<(usize, usize)> {
    let bytes = text.as_bytes();
    let mut matches = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        match class_name_end(bytes, index) {
            Some(end) => {
                matches.push((index, end));
                index = end;
            }
            None => index += 1,
        }
    }
    matches
}

fn is_type_name(type_text: &str, start: usize, end: usize) -> bool {
    let bytes = type_text.as_bytes();
    if start > 0 && matches!(bytes[start - 1], b'$' | b'-' | b'\'' | b'"' | b'.') {
        return false;
    }
    let before = &bytes[..start];
    let count = |quote: u8| before.iter().filter(|&&character| character == quote).count();
    if count(b'\'') % 2 == 1 || count(b'"') % 2 == 1 {
        return false;
    }
    end >= bytes.len() || (bytes[end] != b':' && bytes[end] != b'?')
}

/// The first Doctrine-style annotation opening its arguments, `@Name(`: the
/// name's start and end, and the end of the match.
fn find_annotation(line: &str) -> Option<(usize, usize, usize)> {
    let bytes = line.as_bytes();
    bytes.iter().enumerate().find_map(|(index, &character)| {
        if character != b'@' {
            return None;
        }
        let end = class_name_end(bytes, index + 1)?;
        (bytes.get(end) == Some(&b'(')).then_some((index + 1, end, end + 1))
    })
}

/// Replaces each `"..."` of the text with what replace returns for it; none
/// when replace changed nothing.
fn replace_quoted(text: &str, replace: &mut dyn FnMut(&str) -> Option<String>) -> Option<String> {
    let mut replaced = String::new();
    let mut changed = false;
    let mut last = 0;
    let mut search = 0;
    while let Some(open) = text[search..].find('"').map(|offset| search + offset) {
        let Some(close) = text[open + 1..].find('"').map(|offset| open + 1 + offset) else {
            break;
        };
        if let Some(replacement) = replace(&text[open..=close]) {
            replaced.push_str(&text[last..open]);
            replaced.push_str(&replacement);
            last = close + 1;
            changed = true;
        }
        search = close + 1;
    }
    if !changed {
        return None;
    }
    replaced.push_str(&text[last..]);
    Some(replaced)
}

/// Replaces each `\b(targetEntity|class)(\s*=\s*)"([^"]*)"` of the text with
/// what replace returns for its key, assignment and target; none when replace
/// changed nothing.
fn replace_relation_targets(text: &str, replace: &mut dyn FnMut(&str, &str, &str) -> Option<String>) -> Option<String> {
    let bytes = text.as_bytes();
    let mut replaced = String::new();
    let mut changed = false;
    let mut last = 0;
    let mut index = 0;
    while index < bytes.len() {
        let Some((key_end, assign_end, close)) = relation_target_at(text, index) else {
            index += 1;
            continue;
        };
        if let Some(replacement) = replace(
            &text[index..key_end],
            &text[key_end..assign_end],
            &text[assign_end + 1..close],
        ) {
            replaced.push_str(&text[last..index]);
            replaced.push_str(&replacement);
            last = close + 1;
            changed = true;
        }
        index = close + 1;
    }
    if !changed {
        return None;
    }
    replaced.push_str(&text[last..]);
    Some(replaced)
}

/// Matches a relation target at index: the end of its key, of its assignment,
/// and the offset of its closing quote.
fn relation_target_at(text: &str, index: usize) -> Option<(usize, usize, usize)> {
    let bytes = text.as_bytes();
    if index > 0 && is_word(bytes[index - 1]) {
        return None;
    }
    ["targetEntity", "class"].iter().find_map(|key| {
        if !text[index..].starts_with(key) {
            return None;
        }
        let key_end = index + key.len();
        let equals = skip_spaces(bytes, key_end);
        if bytes.get(equals) != Some(&b'=') {
            return None;
        }
        let assign_end = skip_spaces(bytes, equals + 1);
        if bytes.get(assign_end) != Some(&b'"') {
            return None;
        }
        let close = text[assign_end + 1..].find('"')? + assign_end + 1;
        Some((key_end, assign_end, close))
    })
}
