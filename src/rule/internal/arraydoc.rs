//! Writing the array type of a `@param`, `@return` or `@var` tag into a docblock, as Rector's
//! PhpDocTypeChanger does.

use php_parser::ast::Arena;
use php_parser::token::{Token, TokenId};

use super::docblock::{self, TagLine};
use super::nodeutil::text;
use super::tokens;

fn find_tag(comment: &str, tag_name: &str, variable: &str) -> (Option<usize>, TagLine, usize) {
    let (mut index, mut found, mut count) = (None, TagLine::default(), 0);
    for (line_index, line) in comment.split('\n').enumerate() {
        let Some(tag) = docblock::parse_tag_line(line) else {
            continue;
        };
        if tag.name != tag_name {
            continue;
        }
        if tag_name == "@param" && tag.variable_name() != variable {
            continue;
        }
        index = Some(line_index);
        found = tag;
        count += 1;
    }
    (index, found, count)
}

/// Writes the type into the matching tag of the carrier's docblock, replacing the type of the tag there
/// or appending a new tag; a missing docblock is created. Reports false when nothing changes: the tag
/// repeats, already holds the type, or the docblock's layout gives no safe place for it.
pub fn set_tag_type<'a>(
    arena: &'a Arena,
    carrier: Option<&mut &'a Token<'a>>,
    tag_name: &str,
    variable: &str,
    type_text: &str,
) -> bool {
    let Some(carrier) = carrier else {
        return false;
    };
    let mut new_tag = format!("{tag_name} {type_text}");
    if tag_name == "@param" {
        new_tag.push(' ');
        new_tag.push_str(variable);
    }

    let Some((doc_index, comment)) = docblock::doc_comment(Some(carrier)) else {
        return create_docblock(arena, carrier, &new_tag);
    };
    let free_floating = carrier.free_floating.unwrap_or_default();

    let mut lines: Vec<String> = comment.split('\n').map(str::to_string).collect();
    let (line_index, tag, count) = find_tag(comment, tag_name, variable);
    if count > 1 {
        return false;
    }
    if let Some(line_index) = line_index {
        if tag.r#type == type_text {
            return false;
        }
        let Some(line) = replace_tag_type(&lines[line_index], tag_name, &tag, type_text) else {
            return false;
        };
        lines[line_index] = line;
        write_comment(arena, carrier, doc_index, &lines.join("\n"));
        return true;
    }

    if lines.len() == 1 {
        let indent = indent_before(free_floating, doc_index)
            .or_else(|| indent_before(free_floating, free_floating.len()))
            .unwrap_or_default();
        let trimmed = comment.trim();
        let trimmed = trimmed.strip_prefix("/**").unwrap_or(trimmed);
        let content = trimmed.strip_suffix("*/").unwrap_or(trimmed).trim();
        let mut new_lines = vec!["/**".to_string()];
        if !content.is_empty() {
            new_lines.push(format!("{indent} * {content}"));
        }
        new_lines.push(format!("{indent} * {new_tag}"));
        new_lines.push(format!("{indent} */"));
        write_comment(arena, carrier, doc_index, &new_lines.join("\n"));
        return true;
    }

    let Some(closer) = lines.pop() else {
        return false;
    };
    if closer.trim() != "*/" {
        return false;
    }
    let prefix = closer.find("*/").map_or("", |index| &closer[..index]);
    lines.push(format!("{prefix}* {new_tag}"));
    lines.push(closer.clone());
    write_comment(arena, carrier, doc_index, &lines.join("\n"));
    true
}

fn write_comment<'a>(arena: &'a Arena, carrier: &mut &'a Token<'a>, doc_index: usize, value: &str) {
    let mut trivia = carrier.free_floating.unwrap_or_default().to_vec();
    trivia[doc_index] = *tokens::with_value(arena, &trivia[doc_index], value);
    *carrier = tokens::with_trivia(arena, carrier, Some(arena.alloc_slice_copy(&trivia)));
}

/// Puts the new type in place of the tag's old one, keeping the rest of the line. A typeless
/// `@param $name` gains the type ahead of its variable, a bare tag after its name.
fn replace_tag_type(line: &str, tag_name: &str, tag: &TagLine, type_text: &str) -> Option<String> {
    let tag_end = line.find(tag_name)? + tag_name.len();
    let (head, rest) = line.split_at(tag_end);
    if !tag.r#type.is_empty() {
        let type_index = rest.find(tag.r#type.as_str())?;
        let after = &rest[type_index + tag.r#type.len()..];
        return Some(format!("{head}{}{type_text}{after}", &rest[..type_index]));
    }
    if !tag.variable.is_empty() {
        let variable_index = rest.find(tag.variable.as_str())?;
        return Some(format!(
            "{head}{}{type_text} {}",
            &rest[..variable_index],
            &rest[variable_index..]
        ));
    }
    if !rest.trim().is_empty() {
        return None;
    }
    Some(format!("{head} {type_text}"))
}

/// Puts a one-tag docblock ahead of the carrier, on its own line at the carrier's indentation.
fn create_docblock<'a>(arena: &'a Arena, carrier: &mut &'a Token<'a>, new_tag: &str) -> bool {
    let free_floating = carrier.free_floating.unwrap_or_default();
    if !starts_line(free_floating) {
        return false;
    }
    let indent = match free_floating.last() {
        Some(last) if last.id == TokenId::T_WHITESPACE => {
            let whitespace = text(last.value);
            whitespace.rsplit_once('\n').map_or(whitespace, |(_, indent)| indent)
        }
        _ => "",
    };
    let mut trivia = free_floating.to_vec();
    let comment = format!("/**\n{indent} * {new_tag}\n{indent} */");
    trivia.push(*tokens::token(arena, TokenId::T_DOC_COMMENT, &comment));
    trivia.push(*tokens::token(arena, TokenId::T_WHITESPACE, &format!("\n{indent}")));
    *carrier = tokens::with_trivia(arena, carrier, Some(arena.alloc_slice_copy(&trivia)));
    true
}

/// Whether the carrier opens its line - after a newline or a line comment - or follows nothing but the
/// open tag and whitespace, so a new docblock fits right ahead of it.
fn starts_line(free_floating: &[Token<'_>]) -> bool {
    let Some(last) = free_floating.last() else {
        return false;
    };
    let only_open_tag = free_floating
        .iter()
        .all(|each| matches!(each.id, TokenId::T_WHITESPACE | TokenId::T_OPEN_TAG));
    if only_open_tag {
        return true;
    }
    if last.id != TokenId::T_WHITESPACE {
        return false;
    }
    if text(last.value).contains('\n') {
        return true;
    }
    free_floating.len() >= 2 && {
        let previous = &free_floating[free_floating.len() - 2];
        previous.id == TokenId::T_COMMENT && text(previous.value).ends_with('\n')
    }
}

/// The indentation of the line the token at index starts, read from the whitespace right before it.
fn indent_before<'a>(free_floating: &[Token<'a>], index: usize) -> Option<&'a str> {
    let previous = free_floating.get(index.checked_sub(1)?)?;
    if previous.id != TokenId::T_WHITESPACE {
        return None;
    }
    let whitespace = text(previous.value);
    whitespace.rsplit_once('\n').map(|(_, indent)| indent)
}

/// Which shape a [`Type`] has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Mixed,
    /// The item type of an empty array.
    Never,
    /// A builtin named by `name`: string, int, float, bool, null, true or false.
    Scalar,
    /// An instance of the class `name`, fully qualified without a leading separator.
    Object,
    /// The class-string of the class `name`.
    ClassString,
    /// Maps `key` (none for mixed) to `item` (none for mixed).
    Array,
    /// A `list<item>` read from a docblock.
    List,
    Union,
}

/// The static type of an array or of what it holds.
#[derive(Debug, Clone, PartialEq)]
pub struct Type {
    pub kind: Kind,
    pub name: String,
    pub key: Option<Box<Type>>,
    pub item: Option<Box<Type>>,
    pub members: Vec<Type>,
}

impl Type {
    fn of_kind(kind: Kind) -> Type {
        Type {
            kind,
            name: String::new(),
            key: None,
            item: None,
            members: Vec::new(),
        }
    }

    fn scalar(name: &str) -> Type {
        Type {
            name: name.to_string(),
            ..Type::of_kind(Kind::Scalar)
        }
    }

    fn array_of(key: Option<Type>, item: Option<Type>) -> Type {
        Type {
            key: key.map(Box::new),
            item: item.map(Box::new),
            ..Type::of_kind(Kind::Array)
        }
    }

    /// Reads a `list<T>` as the array of T under an int key it is.
    pub fn as_array(&self) -> Type {
        if self.kind == Kind::List {
            return Type::array_of(Some(Type::scalar("int")), self.item.as_deref().cloned());
        }
        self.clone()
    }
}

fn is_mixed_type(typ: Option<&Type>) -> bool {
    typ.is_none_or(|typ| typ.kind == Kind::Mixed)
}

/// PHPStan's type-only description, which orders union members.
fn describe(typ: &Type) -> String {
    match typ.kind {
        Kind::Scalar | Kind::Object => typ.name.clone(),
        Kind::ClassString => format!("class-string<{}>", typ.name),
        Kind::Array => "array".to_string(),
        Kind::List => "list".to_string(),
        Kind::Never => "never".to_string(),
        _ => "mixed".to_string(),
    }
}

/// Joins types as PHPStan's TypeCombinator does for the shapes modelled here:
/// duplicates collapse, mixed swallows everything, true and false make bool,
/// string swallows a class-string, and arrays merge into one array of the
/// joined keys and items.
pub fn union(types: Vec<Type>) -> Type {
    let mut flat = Vec::new();
    for typ in types {
        if typ.kind == Kind::Union {
            flat.extend(typ.members);
        } else {
            flat.push(typ);
        }
    }

    let mut arrays = Vec::new();
    let mut members: Vec<Type> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let (mut has_string, mut has_true, mut has_false) = (false, false, false);
    for typ in flat {
        match typ.kind {
            Kind::Mixed => return Type::of_kind(Kind::Mixed),
            Kind::Never => continue,
            Kind::Array | Kind::List => {
                arrays.push(typ);
                continue;
            }
            _ => {}
        }
        if !seen.insert(describe(&typ)) {
            continue;
        }
        if typ.kind == Kind::Scalar {
            has_string |= typ.name == "string";
            has_true |= typ.name == "true";
            has_false |= typ.name == "false";
        }
        members.push(typ);
    }

    let is_constant_boolean = |typ: &Type| typ.kind == Kind::Scalar && (typ.name == "true" || typ.name == "false");
    members.retain(|typ| {
        !(has_string && typ.kind == Kind::ClassString) && !(has_true && has_false && is_constant_boolean(typ))
    });
    if has_true && has_false && !seen.contains("bool") {
        members.push(Type::scalar("bool"));
    }
    if seen.contains("bool") {
        members.retain(|typ| !is_constant_boolean(typ));
    }

    if let Some(merged) = merge_arrays(arrays) {
        members.push(merged);
    }

    match members.len() {
        0 => Type::of_kind(Kind::Never),
        1 => members.remove(0),
        _ => Type {
            members,
            ..Type::of_kind(Kind::Union)
        },
    }
}

/// Joins arrays into one; a lone list stays a list.
fn merge_arrays(mut arrays: Vec<Type>) -> Option<Type> {
    match arrays.len() {
        0 => return None,
        1 => return arrays.pop(),
        _ => {}
    }
    let mut keys = Vec::new();
    let mut items = Vec::new();
    let mut mixed_key = false;
    for array in arrays {
        items.push(array.item.map_or_else(|| Type::of_kind(Kind::Mixed), |item| *item));
        let key = if array.kind == Kind::List {
            Some(Type::scalar("int"))
        } else {
            array.key.map(|key| *key)
        };
        if is_mixed_type(key.as_ref()) {
            mixed_key = true;
        }
        keys.extend(key);
    }
    let key = (!mixed_key).then(|| union(keys));
    Some(Type::array_of(key, Some(union(items))))
}

/// Splits a docblock type into its tokens: names, `[]`, punctuation and any
/// other single character, whitespace dropped.
fn doc_tokens(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut tokens = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if let Some(end) = doc_name_end(bytes, index) {
            tokens.push(&text[index..end]);
            index = end;
            continue;
        }
        if bytes[index..].starts_with(b"[]") {
            tokens.push("[]");
            index += 2;
            continue;
        }
        if bytes[index].is_ascii_whitespace() {
            index += 1;
            continue;
        }
        let width = text[index..].chars().next().map_or(1, char::len_utf8);
        tokens.push(&text[index..index + width]);
        index += width;
    }
    tokens
}

fn is_name_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_'
}

fn is_name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// The end of a `\?Name(\Name)*` starting at index.
fn doc_name_end(bytes: &[u8], index: usize) -> Option<usize> {
    let mut position = index;
    if bytes.get(position) == Some(&b'\\') {
        position += 1;
    }
    if !bytes.get(position).copied().is_some_and(is_name_start) {
        return None;
    }
    loop {
        while bytes.get(position).copied().is_some_and(is_name_byte) {
            position += 1;
        }
        if bytes.get(position) == Some(&b'\\') && bytes.get(position + 1).copied().is_some_and(is_name_start) {
            position += 1;
            continue;
        }
        return Some(position);
    }
}

fn is_doc_name(token: &str) -> bool {
    !token.is_empty() && doc_name_end(token.as_bytes(), 0) == Some(token.len())
}

/// Reads a docblock type made of builtins, classes, `T[]`, `array<V>`,
/// `array<K, V>`, `list<V>` and unions of those, resolving class names against
/// the file's imports. Anything else - shapes, nullable `?T`, pseudo types like
/// `non-empty-array` - gives none.
pub fn parse_doc(text: &str, imports: Option<&super::docclass::Imports>) -> Option<Type> {
    let mut parser = DocParser {
        tokens: doc_tokens(text),
        position: 0,
        imports,
    };
    let typ = parser.union()?;
    (parser.position == parser.tokens.len()).then_some(typ)
}

struct DocParser<'s, 'i> {
    tokens: Vec<&'s str>,
    position: usize,
    imports: Option<&'i super::docclass::Imports>,
}

impl DocParser<'_, '_> {
    fn peek(&self) -> &str {
        self.tokens.get(self.position).copied().unwrap_or_default()
    }

    fn union(&mut self) -> Option<Type> {
        let mut members = vec![self.member()?];
        while self.peek() == "|" {
            self.position += 1;
            members.push(self.member()?);
        }
        if members.len() == 1 {
            return members.pop();
        }
        Some(union(members))
    }

    fn member(&mut self) -> Option<Type> {
        let mut typ = self.atom()?;
        while self.peek() == "[]" {
            self.position += 1;
            typ = Type::array_of(None, Some(typ));
        }
        Some(typ)
    }

    fn atom(&mut self) -> Option<Type> {
        let name = self.peek().to_string();
        if !is_doc_name(&name) {
            return None;
        }
        self.position += 1;

        if self.peek() == "<" {
            self.position += 1;
            let mut arguments = vec![self.union()?];
            while self.peek() == "," {
                self.position += 1;
                arguments.push(self.union()?);
            }
            if self.peek() != ">" {
                return None;
            }
            self.position += 1;
            let mut arguments = arguments.into_iter();
            return match (name.as_str(), arguments.len()) {
                ("array", 1) => Some(Type::array_of(None, arguments.next())),
                ("array", 2) => {
                    let key = arguments.next();
                    Some(Type::array_of(key, arguments.next()))
                }
                ("list", 1) => Some(Type {
                    item: arguments.next().map(Box::new),
                    ..Type::of_kind(Kind::List)
                }),
                _ => None,
            };
        }

        match name.as_str() {
            "string" | "int" | "float" | "bool" | "null" | "true" | "false" => return Some(Type::scalar(&name)),
            "mixed" => return Some(Type::of_kind(Kind::Mixed)),
            "array" => return Some(Type::array_of(None, None)),
            _ => {}
        }
        // a lowercase word is a pseudo type, not a class
        if name.to_lowercase() == name && !name.contains('\\') {
            return None;
        }
        if ["self", "static", "parent"]
            .iter()
            .any(|keyword| name.eq_ignore_ascii_case(keyword))
        {
            return None;
        }
        let class_name = self.imports?.resolve(&name)?;
        Some(Type {
            name: class_name,
            ..Type::of_kind(Kind::Object)
        })
    }
}

#[cfg(test)]
mod tests {
    use php_parser::ast::Node;

    use super::*;
    use crate::testing::{print, with_root};

    fn source(before: &str) -> String {
        format!("<?php\nclass SomeClass\n{{\n    {before}public function run()\n    {{\n    }}\n}}")
    }

    /// Runs set_tag_type on the method of the source, returning whether it wrote and the printed tree.
    fn set_on_method(before: &str, tag_name: &str, variable: &str, type_text: &str) -> (bool, String) {
        with_root(&source(before), |arena, root| {
            let Node::Root(file) = root else {
                panic!("root node");
            };
            let Some([Node::StmtClass(class), ..]) = file.stmts.as_deref_mut() else {
                panic!("class");
            };
            let Some([Node::StmtClassMethod(method), ..]) = class.stmts.as_deref_mut() else {
                panic!("method");
            };
            let carrier = docblock::method_leading_token_mut(method);
            let written = set_tag_type(arena, carrier, tag_name, variable, type_text);
            (written, print(root))
        })
    }

    #[test]
    fn set_tag_type_return() {
        let cases = [
            ("creates a docblock", "", "/**\n     * @return int[]\n     */\n    "),
            (
                "creates a docblock after a line comment",
                "// note\n    ",
                "// note\n    /**\n     * @return int[]\n     */\n    ",
            ),
            (
                "appends to a docblock",
                "/**\n     * Text\n     */\n    ",
                "/**\n     * Text\n     * @return int[]\n     */\n    ",
            ),
            (
                "expands a single-line docblock",
                "/** Text */\n    ",
                "/**\n     * Text\n     * @return int[]\n     */\n    ",
            ),
            (
                "replaces the type and keeps the description",
                "/**\n     * @return array the items\n     */\n    ",
                "/**\n     * @return int[] the items\n     */\n    ",
            ),
            (
                "types a bare tag",
                "/**\n     * @return\n     */\n    ",
                "/**\n     * @return int[]\n     */\n    ",
            ),
        ];
        for (name, before, expected) in cases {
            let (written, actual) = set_on_method(before, "@return", "", "int[]");
            assert!(written, "{name}: expected the tag to be written");
            assert_eq!(actual, source(expected), "{name}");
        }
    }

    #[test]
    fn set_tag_type_param() {
        let (written, actual) = set_on_method("", "@param", "$items", "string[]");
        assert!(written);
        assert_eq!(actual, source("/**\n     * @param string[] $items\n     */\n    "));
    }

    #[test]
    fn set_tag_type_types_typeless_param() {
        let before = "/**\n     * @param $items the items\n     */\n    ";
        let (written, actual) = set_on_method(before, "@param", "$items", "string[]");
        assert!(written);
        assert_eq!(
            actual,
            source("/**\n     * @param string[] $items the items\n     */\n    ")
        );
    }

    #[test]
    fn set_tag_type_skips_several_return_tags() {
        let before = "/**\n     * @return array\n     * @return mixed\n     */\n    ";
        let (written, _) = set_on_method(before, "@return", "", "int[]");
        assert!(!written);
    }
}
