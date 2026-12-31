//! Reads Doctrine-style annotations out of a docblock
//! (`@ORM\Column(type="string")`), prints PHP string literals, and moves parsed
//! attribute groups onto a node. Backs the annotation-to-attribute rules.

use php_parser::ast::{Arena, Attribute, Node, Vec};
use php_parser::version::Version;
use php_parser::visitor::leading::leading_token_mut;
use php_parser::visitor::nsresolver::resolved_name;
use php_parser::{Config, parse as parse_php};

use super::docblock;
use super::nodeutil::{name_text, text};
use super::nodewalk::{leading_token, token_text};
use super::tokens;

/// The kind of an annotation value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    String,
    Integer,
    Float,
    Bool,
    Null,
    /// A bare word: a class constant fetch when it holds `::`, a string otherwise.
    Identifier,
    Array,
    Nested,
}

/// One annotation value.
#[derive(Debug, Clone, PartialEq)]
pub struct Value {
    pub kind: Kind,
    /// The string content, the number, the bool or the bare word.
    pub text: String,
    pub items: std::vec::Vec<Item>,
    /// The nested annotation of a Nested value.
    pub annotation: Option<Box<Annotation>>,
}

impl Value {
    fn new(kind: Kind, text: &str) -> Self {
        Value {
            kind,
            text: text.to_string(),
            items: std::vec::Vec::new(),
            annotation: None,
        }
    }
}

/// A value with its optional key, in an argument list or a `{...}` array.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub key: Option<Box<Value>>,
    pub value: Value,
}

impl Item {
    /// The key as a name, when it is a quoted string or a bare word without `::`.
    pub fn key_name(&self) -> Option<&str> {
        let key = self.key.as_ref()?;
        match key.kind {
            Kind::String => Some(&key.text),
            Kind::Identifier if !key.text.contains("::") => Some(&key.text),
            _ => None,
        }
    }
}

/// `@Name` with its arguments.
#[derive(Debug, Clone, PartialEq)]
pub struct Annotation {
    /// Spelled as written, without the `@`.
    pub name: String,
    pub items: std::vec::Vec<Item>,
}

/// One `@Name` tag opening a docblock line.
#[derive(Debug, Clone, PartialEq)]
pub struct Tag {
    /// Spelled as written, without the `@`.
    pub name: String,
    /// The comment lines the tag spans, its closing parenthesis included.
    pub start_line: usize,
    pub end_line: usize,
    /// The parsed arguments; None when they could not be read.
    pub annotation: Option<Annotation>,
    /// The text after the closing parenthesis on its line.
    pub trailing: String,
    /// The text after the name, up to the next tag, read as a plain tag value.
    pub description: String,
    /// The last line the description spans.
    pub description_end_line: usize,
}

/// Swaps the lines a tag spans for new text lines, given without the `*`.
#[derive(Debug, Clone, PartialEq)]
pub struct Replacement {
    pub start_line: usize,
    pub end_line: usize,
    pub lines: std::vec::Vec<String>,
}

/// A multi-line doc comment split into lines.
#[derive(Debug, Clone)]
pub struct Docblock {
    lines: std::vec::Vec<String>,
}

/// Reads a multi-line doc comment; a one-line docblock is not supported.
pub fn parse(comment: &str) -> Option<Docblock> {
    let lines: std::vec::Vec<String> = comment.split('\n').map(str::to_string).collect();
    let last = lines.last()?;
    if lines.len() < 3 || lines[0].trim() != "/**" || last.trim() != "*/" {
        return None;
    }
    Some(Docblock { lines })
}

/// A one-line `/** @tag value */` as the multi-line form, which goes as a
/// whole once its tag is removed; any other docblock as it is.
pub fn multi_line(comment: &str) -> String {
    match comment.strip_prefix("/**").and_then(|inner| inner.strip_suffix("*/")) {
        Some(inner) if !comment.contains('\n') => format!("/**\n * {}\n */", inner.trim()),
        _ => comment.to_string(),
    }
}

/// The rewritten form of a [`multi_line`] docblock put back on one line, when it was written so.
pub fn restore_one_line(original: &str, rewritten: String) -> String {
    if original.contains('\n') {
        return rewritten;
    }
    let text = rewritten
        .strip_prefix("/**\n * ")
        .and_then(|inner| inner.strip_suffix("\n */"))
        .filter(|inner| !inner.contains('\n'));
    match text {
        Some(text) => format!("/** {text} */"),
        None => rewritten,
    }
}

/// Length of the `[ \t]*\*[ \t]?` prefix opening a docblock line, if any.
fn line_prefix_length(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut position = bytes.iter().take_while(|&&byte| byte == b' ' || byte == b'\t').count();
    if bytes.get(position) != Some(&b'*') {
        return None;
    }
    position += 1;
    if matches!(bytes.get(position), Some(b' ' | b'\t')) {
        position += 1;
    }
    Some(position)
}

impl Docblock {
    fn content(&self, index: usize) -> &str {
        let line = &self.lines[index];
        line_prefix_length(line).map_or(line, |length| &line[length..])
    }

    fn prefix(&self, index: usize) -> &str {
        let line = self.lines.get(index).map_or("", String::as_str);
        line_prefix_length(line).map_or("", |length| &line[..length])
    }

    /// The tags opening a line, with their arguments parsed.
    pub fn tags(&self) -> std::vec::Vec<Tag> {
        let mut tags = std::vec::Vec::new();
        let last = self.lines.len() - 1;
        let mut index = 1;
        while index < last {
            let content = self.content(index).trim_start_matches([' ', '\t']);
            let Some(after_at) = content.strip_prefix('@') else {
                index += 1;
                continue;
            };
            let name_length = name_length(after_at.as_bytes());
            if name_length == 0 {
                index += 1;
                continue;
            }
            let name = &after_at[..name_length];
            let after = &after_at[name_length..];

            let mut description_end = index;
            let mut description = vec![after.trim().to_string()];
            for next in index + 1..last {
                let next_content = self.content(next).trim();
                if next_content.starts_with('@') {
                    break;
                }
                description.push(next_content.to_string());
                description_end = next;
            }
            let description = description.join("\n").trim_end_matches([' ', '\t', '\n']).to_string();
            let mut tag = Tag {
                name: name.to_string(),
                start_line: index,
                end_line: index,
                annotation: None,
                trailing: String::new(),
                description_end_line: (index + description.matches('\n').count()).min(description_end),
                description,
            };

            if after.starts_with('(') {
                let raw = format!("{after}\n{}", self.lines[index + 1..last].join("\n"));
                if let Some((items, end)) = parse_arguments(&raw) {
                    tag.annotation = Some(Annotation {
                        name: name.to_string(),
                        items,
                    });
                    tag.end_line = index + raw[..end].matches('\n').count();
                    let line_rest = raw[end..].split('\n').next().unwrap_or_default();
                    tag.trailing = line_rest.trim().to_string();
                }
            } else if after.is_empty() || after.starts_with([' ', '\t']) {
                tag.annotation = Some(Annotation {
                    name: name.to_string(),
                    items: std::vec::Vec::new(),
                });
            }
            // nested annotations on the lines below belong to this one
            index = tag.end_line + 1;
            tags.push(tag);
        }
        tags
    }

    /// Applies the replacements and tidies the blank lines left behind.
    pub fn rewrite(&self, replacements: &[Replacement]) -> String {
        let mut replacements = replacements.to_vec();
        replacements.sort_by_key(|replacement| replacement.start_line);

        let mut result = vec![self.lines[0].clone()];
        let mut index = 1;
        for replacement in &replacements {
            result.extend_from_slice(self.lines.get(index..replacement.start_line).unwrap_or_default());
            let prefix = self.prefix(replacement.start_line);
            for line in &replacement.lines {
                if line.is_empty() {
                    result.push(prefix.trim_end_matches([' ', '\t']).to_string());
                } else {
                    result.push(format!("{prefix}{line}"));
                }
            }
            index = replacement.end_line + 1;
        }
        result.extend_from_slice(self.lines.get(index..).unwrap_or_default());
        docblock::tidy(&result.join("\n"))
    }
}

/// Length of the `\\?[A-Za-z_][A-Za-z0-9_]*(\\[A-Za-z_][A-Za-z0-9_]*)*` match
/// at the start, 0 when there is none.
fn name_length(bytes: &[u8]) -> usize {
    let start = usize::from(bytes.first() == Some(&b'\\'));
    let segment = identifier_length(&bytes[start..]);
    if segment == 0 {
        return 0;
    }
    let mut position = start + segment;
    while bytes.get(position) == Some(&b'\\') {
        let segment = identifier_length(&bytes[position + 1..]);
        if segment == 0 {
            break;
        }
        position += 1 + segment;
    }
    position
}

/// Length of the `[A-Za-z_][A-Za-z0-9_]*` match at the start, 0 when there is none.
fn identifier_length(bytes: &[u8]) -> usize {
    match bytes.first() {
        Some(byte) if byte.is_ascii_alphabetic() || *byte == b'_' => {
            1 + bytes[1..]
                .iter()
                .take_while(|byte| byte.is_ascii_alphanumeric() || **byte == b'_')
                .count()
        }
        _ => 0,
    }
}

/// Length of the `-?[0-9]+(\.[0-9]+)?` match at the start, 0 when there is none.
fn number_length(bytes: &[u8]) -> usize {
    let sign = usize::from(bytes.first() == Some(&b'-'));
    let digits = |from: usize| {
        bytes[from.min(bytes.len())..]
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count()
    };
    let integer = digits(sign);
    if integer == 0 {
        return 0;
    }
    let position = sign + integer;
    if bytes.get(position) == Some(&b'.') {
        let fraction = digits(position + 1);
        if fraction > 0 {
            return position + 1 + fraction;
        }
    }
    position
}

/// Length of a name optionally followed by `::constant`, 0 when there is none.
fn word_length(bytes: &[u8]) -> usize {
    let name = name_length(bytes);
    if name == 0 {
        return 0;
    }
    if bytes[name..].starts_with(b"::") {
        let constant = identifier_length(&bytes[name + 2..]);
        if constant > 0 {
            return name + 2 + constant;
        }
    }
    name
}

/// Reads the `(...)` argument list opening text, returning its items and the
/// offset just past the closing parenthesis.
fn parse_arguments(text: &str) -> Option<(std::vec::Vec<Item>, usize)> {
    let mut reader = ValueReader { text, position: 0 };
    let items = reader.list(b'(', b')')?;
    Some((items, reader.position))
}

struct ValueReader<'t> {
    text: &'t str,
    position: usize,
}

impl ValueReader<'_> {
    fn bytes(&self) -> &[u8] {
        self.text.as_bytes()
    }

    /// Steps over whitespace and the `*` that opens a docblock line.
    fn skip_space(&mut self) {
        let mut line_start = false;
        while let Some(&character) = self.bytes().get(self.position) {
            match character {
                b'\n' => line_start = true,
                b' ' | b'\t' | b'\r' => {}
                b'*' if line_start => line_start = false,
                _ => return,
            }
            self.position += 1;
        }
    }

    fn peek(&self) -> u8 {
        self.bytes().get(self.position).copied().unwrap_or(0)
    }

    /// Reads items up to the closing bracket; a trailing comma is allowed.
    fn list(&mut self, open: u8, closing: u8) -> Option<std::vec::Vec<Item>> {
        if self.peek() != open {
            return None;
        }
        self.position += 1;

        let mut items = std::vec::Vec::new();
        loop {
            self.skip_space();
            if self.peek() == closing {
                self.position += 1;
                return Some(items);
            }
            items.push(self.item()?);

            self.skip_space();
            match self.peek() {
                b',' => self.position += 1,
                character if character == closing => {
                    self.position += 1;
                    return Some(items);
                }
                _ => return None,
            }
        }
    }

    fn item(&mut self) -> Option<Item> {
        let value = self.value()?;
        self.skip_space();
        if !matches!(self.peek(), b'=' | b':') {
            return Some(Item { key: None, value });
        }
        if !matches!(value.kind, Kind::String | Kind::Identifier | Kind::Integer) {
            return None;
        }
        self.position += 1;
        self.skip_space();
        let keyed = self.value()?;
        Some(Item {
            key: Some(Box::new(value)),
            value: keyed,
        })
    }

    fn value(&mut self) -> Option<Value> {
        match self.peek() {
            b'"' => return self.quoted(),
            b'{' => {
                let items = self.list(b'{', b'}')?;
                return Some(Value {
                    items,
                    ..Value::new(Kind::Array, "")
                });
            }
            b'@' => {
                self.position += 1;
                let length = name_length(&self.bytes()[self.position..]);
                if length == 0 {
                    return None;
                }
                let name = self.text[self.position..self.position + length].to_string();
                self.position += length;
                let mut annotation = Annotation {
                    name,
                    items: std::vec::Vec::new(),
                };
                if self.peek() == b'(' {
                    annotation.items = self.list(b'(', b')')?;
                }
                return Some(Value {
                    annotation: Some(Box::new(annotation)),
                    ..Value::new(Kind::Nested, "")
                });
            }
            _ => {}
        }

        let rest = &self.text[self.position..];
        let number = number_length(rest.as_bytes());
        if number > 0 {
            self.position += number;
            let number = &rest[..number];
            let kind = if number.contains('.') {
                Kind::Float
            } else {
                Kind::Integer
            };
            return Some(Value::new(kind, number));
        }
        let word = word_length(rest.as_bytes());
        if word == 0 {
            return None;
        }
        self.position += word;
        let word = &rest[..word];
        let lowered = word.to_lowercase();
        match lowered.as_str() {
            "true" | "false" => Some(Value::new(Kind::Bool, &lowered)),
            "null" => Some(Value::new(Kind::Null, "")),
            _ => Some(Value::new(Kind::Identifier, word)),
        }
    }

    /// Reads a double-quoted string; `""` escapes a quote.
    fn quoted(&mut self) -> Option<Value> {
        self.position += 1;
        let mut content = std::vec::Vec::new();
        while let Some(&character) = self.bytes().get(self.position) {
            self.position += 1;
            if character != b'"' {
                content.push(character);
                continue;
            }
            if self.peek() == b'"' {
                content.push(b'"');
                self.position += 1;
                continue;
            }
            let content = String::from_utf8_lossy(&content);
            return Some(Value::new(Kind::String, &strip_star_prefixes(&content)));
        }
        None
    }
}

/// Drops the `[ \t]*\*` that opens each line of a string spanning lines.
fn strip_star_prefixes(text: &str) -> String {
    text.split('\n')
        .map(|line| line.trim_start_matches([' ', '\t']).strip_prefix('*').unwrap_or(line))
        .collect::<std::vec::Vec<_>>()
        .join("\n")
}

/// Prints a string; a top-level argument takes double quotes for a one-line
/// string holding a `'`, as Rector does.
pub fn string_literal(text: &str, top_level: bool) -> String {
    if top_level && text.contains('\'') && !text.contains('\n') {
        return double_quoted(text);
    }
    single_quoted(text)
}

/// Prints a string the way php-parser does: a backslash is doubled only before
/// a quote, a backslash or the end, or after another backslash.
pub fn single_quoted(text: &str) -> String {
    let characters: std::vec::Vec<char> = text.chars().collect();
    let mut quoted = String::from("'");
    for (index, &character) in characters.iter().enumerate() {
        match character {
            '\'' => quoted.push_str("\\'"),
            '\\' => {
                let next = characters.get(index + 1);
                let previous = index.checked_sub(1).map(|previous| characters[previous]);
                if matches!(next, None | Some('\'' | '\\')) || previous == Some('\\') {
                    quoted.push_str("\\\\");
                } else {
                    quoted.push('\\');
                }
            }
            _ => quoted.push(character),
        }
    }
    quoted.push('\'');
    quoted
}

/// Prints a string in double quotes, escaped as php-parser does.
pub fn double_quoted(text: &str) -> String {
    let mut quoted = String::from("\"");
    for character in text.chars() {
        match character {
            '\\' => quoted.push_str("\\\\"),
            '"' => quoted.push_str("\\\""),
            '$' => quoted.push_str("\\$"),
            '\n' => quoted.push_str("\\n"),
            '\r' => quoted.push_str("\\r"),
            '\t' => quoted.push_str("\\t"),
            '\u{b}' => quoted.push_str("\\v"),
            '\u{c}' => quoted.push_str("\\f"),
            _ => quoted.push(character),
        }
    }
    quoted.push('"');
    quoted
}

/// The attribute groups of the node kinds an annotation converts on.
fn attribute_groups_mut<'t, 'a>(node: &'t mut Node<'a>) -> Option<&'t mut Option<Vec<'a, Node<'a>>>> {
    match node {
        Node::StmtClass(typed) => Some(&mut typed.attr_groups),
        Node::StmtInterface(typed) => Some(&mut typed.attr_groups),
        Node::StmtPropertyList(typed) => Some(&mut typed.attr_groups),
        Node::StmtClassMethod(typed) => Some(&mut typed.attr_groups),
        Node::StmtFunction(typed) => Some(&mut typed.attr_groups),
        Node::Parameter(typed) => Some(&mut typed.attr_groups),
        _ => None,
    }
}

fn attribute_groups<'t, 'a>(node: &'t Node<'a>) -> &'t [Node<'a>] {
    let groups = match node {
        Node::StmtClass(typed) => &typed.attr_groups,
        Node::StmtInterface(typed) => &typed.attr_groups,
        Node::StmtPropertyList(typed) => &typed.attr_groups,
        Node::StmtClassMethod(typed) => &typed.attr_groups,
        Node::StmtFunction(typed) => &typed.attr_groups,
        Node::Parameter(typed) => &typed.attr_groups,
        _ => return &[],
    };
    groups.as_deref().unwrap_or_default()
}

fn takes_attributes(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::StmtClass(_)
            | Node::StmtInterface(_)
            | Node::StmtPropertyList(_)
            | Node::StmtClassMethod(_)
            | Node::StmtFunction(_)
            | Node::Parameter(_)
    )
}

/// Index and text of the doc comment above a node that takes attributes.
pub fn doc_comment<'a>(node: &Node<'a>) -> Option<(usize, &'a str)> {
    if !takes_attributes(node) {
        return None;
    }
    docblock::doc_comment(leading_token(node))
}

/// Writes the rewritten doc comment of the node, removing it when nothing but
/// its scaffolding is left.
pub fn update_doc_comment<'a>(arena: &'a Arena, node: &mut Node<'a>, doc_index: usize, comment: &str) {
    if !takes_attributes(node) {
        return;
    }
    if let Some(carrier) = leading_token_mut(node) {
        docblock::update(arena, carrier, doc_index, comment);
    }
}

/// Parses `#[text]` into an attribute group node.
pub fn parse_attribute<'a>(arena: &'a Arena, text: &str) -> Option<Node<'a>> {
    let source: &'a str = arena.alloc_str(&format!("<?php\n#[{text}]\nfunction reco_attribute_holder() {{}}\n"));
    let config = Config {
        version: Some(Version::new(8, 4)),
    };
    let result = parse_php(arena, source.as_bytes(), config).ok()?;
    if !result.errors.is_empty() {
        return None;
    }
    let Node::Root(root) = result.root? else {
        return None;
    };
    let stmts = root.stmts.as_mut()?;
    if stmts.len() != 1 {
        return None;
    }
    let Node::StmtFunction(function) = &mut stmts[0] else {
        return None;
    };
    let groups = function.attr_groups.as_mut()?;
    if groups.len() != 1 {
        return None;
    }
    let mut group = groups.pop()?;
    let Node::AttributeGroup(attribute_group) = &mut group else {
        return None;
    };
    for attribute in attribute_group.attrs.iter_mut().flatten() {
        if let Node::Attribute(attribute) = attribute
            && let Some(name @ Node::Name(_)) = attribute.name.as_mut()
        {
            name.attributes_mut().set(arena, ADDED_SHORT_NAME, "1");
        }
    }
    Some(group)
}

/// Attribute key marking the short attribute names [`parse_attribute`] adds: Rector creates them without a
/// namespaced name, so rules reading the name of an attribute in the same run don't match them.
pub const ADDED_SHORT_NAME: &str = "addedShortName";

/// Whether the node already has the attribute of a class the group adds, with the same arguments.
pub fn has_equal_attribute(node: &Node<'_>, attribute_class: &str, group: &Node<'_>) -> bool {
    let Node::AttributeGroup(group) = group else {
        return false;
    };
    let Some(Node::Attribute(added)) = group.attrs.as_deref().and_then(<[_]>::first) else {
        return false;
    };
    let attribute_class = attribute_class.trim_start_matches('\\');
    attribute_groups(node).iter().any(|group| {
        let Node::AttributeGroup(group) = group else {
            return false;
        };
        group.attrs.iter().flatten().any(|attribute| {
            matches!(attribute, Node::Attribute(attribute)
                if attribute.name.as_ref().is_some_and(|name| class_name(name).eq_ignore_ascii_case(attribute_class))
                    && arguments_text(attribute) == arguments_text(added))
        })
    })
}

/// The arguments of an attribute, with `Foo::class` spelled with the full class name.
fn arguments_text(attribute: &Attribute<'_>) -> std::vec::Vec<String> {
    let text = |argument: &Node<'_>| match argument {
        Node::Argument(typed) if typed.name.is_none() => match &typed.expr {
            Some(Node::ExprClassConstFetch(fetch)) => {
                if let (Some(class), Some(constant)) = (&fetch.class, &fetch.r#const)
                    && !name_text(class).is_empty()
                {
                    return format!("{}::{}", class_name(class).to_lowercase(), token_text(constant));
                }
                token_text(argument)
            }
            _ => token_text(argument),
        },
        _ => token_text(argument),
    };
    attribute.args.iter().flatten().map(text).collect()
}

/// The full name of a class, as written when it was not resolved.
fn class_name(name: &Node<'_>) -> String {
    resolved_name(name).map_or_else(
        || name_text(name),
        |resolved| resolved.trim_start_matches('\\').to_string(),
    )
}

/// Puts each group on its own line after the node's attributes; a node without
/// attributes hands its leading comments to the first group, so a kept
/// docblock stays above.
pub fn append_groups<'a>(arena: &'a Arena, node: &mut Node<'a>, groups: std::vec::Vec<Node<'a>>) {
    if !takes_attributes(node) || groups.is_empty() {
        return;
    }
    let indent = indentation(node);
    for mut group in groups {
        let line_break = tokens::whitespace(arena, &format!("\n{indent}"));
        let has_groups = attribute_groups_mut(node)
            .and_then(|target| target.as_ref())
            .is_some_and(|target| !target.is_empty());
        let trivia = match leading_token_mut(node) {
            Some(leading) if !has_groups => {
                let own = leading.free_floating;
                *leading = tokens::with_trivia(arena, leading, line_break);
                own
            }
            _ => line_break,
        };
        if let Node::AttributeGroup(typed) = &mut group
            && let Some(open) = typed.open_attribute_tkn
        {
            typed.open_attribute_tkn = Some(tokens::with_trivia(arena, open, trivia));
        }
        if let Some(target) = attribute_groups_mut(node) {
            target.get_or_insert_with(|| Vec::new_in(arena)).push(group);
        }
    }
}

/// The indentation a node's first line sits at, "" when its leading trivia
/// holds no line break followed by plain whitespace.
fn indentation(node: &Node<'_>) -> String {
    let Some(leading) = leading_token(node) else {
        return String::new();
    };
    let trivia: String = leading
        .free_floating
        .unwrap_or_default()
        .iter()
        .map(|each| text(each.value))
        .collect();
    let Some((_, indent)) = trivia.rsplit_once('\n') else {
        return String::new();
    };
    if !indent.trim_start_matches([' ', '\t']).is_empty() {
        return String::new();
    }
    indent.to_string()
}

/// The lines a tag's trailing text keeps once the tag is gone: the text when it holds a letter.
pub fn trailing_lines(tag: &Tag) -> std::vec::Vec<String> {
    if tag.trailing.is_empty() || !tag.trailing.chars().any(char::is_alphabetic) {
        return std::vec::Vec::new();
    }
    vec![tag.trailing.clone()]
}

/// Whether the items hold a nested annotation, directly or inside an array.
pub fn has_nested(items: &[Item]) -> bool {
    items.iter().any(|item| {
        item.value.kind == Kind::Nested || (item.value.kind == Kind::Array && has_nested(&item.value.items))
    })
}

/// One rendered attribute argument.
#[derive(Debug, Clone)]
pub struct Argument {
    /// The named-argument name, empty for a positional one.
    pub name: String,
    /// The source value, kept so callers can adjust it before printing.
    pub value: Value,
    /// Overrides how value prints, when not empty.
    pub printed: String,
}

/// Turns the annotation items into arguments: a string key names the argument.
pub fn arguments(items: &[Item]) -> std::vec::Vec<Argument> {
    items
        .iter()
        .map(|item| Argument {
            name: item.key_name().unwrap_or_default().to_string(),
            value: item.value.clone(),
            printed: String::new(),
        })
        .collect()
}

/// Prints annotation values as PHP expressions.
#[derive(Debug, Clone, Copy)]
pub struct Renderer {
    /// Allows `new Foo(...)` for a nested annotation (PHP 8.1+).
    pub nested_attributes: bool,
}

impl Renderer {
    /// Prints a value; at the top level a numeric string becomes a number, as Rector does.
    pub fn expression(&self, value: &Value, top_level: bool) -> Option<String> {
        match value.kind {
            Kind::String => {
                if top_level && let Some(number) = numeric_string(&value.text) {
                    return Some(number);
                }
                Some(string_literal(&value.text, top_level))
            }
            Kind::Integer => value.text.parse::<i64>().ok().map(|number| number.to_string()),
            // Rector reads a bare float as a string
            Kind::Float => self.expression(&Value::new(Kind::String, &value.text), top_level),
            Kind::Bool => Some(value.text.clone()),
            Kind::Null => Some("null".to_string()),
            Kind::Identifier => {
                if is_class_constant(&value.text) {
                    return Some(value.text.clone());
                }
                self.expression(&Value::new(Kind::String, &value.text), top_level)
            }
            Kind::Array => {
                let mut parts = std::vec::Vec::with_capacity(value.items.len());
                for item in &value.items {
                    let mut printed = self.expression(&item.value, false)?;
                    if let Some(key) = &item.key {
                        printed = format!("{} => {printed}", self.key(key)?);
                    }
                    parts.push(printed);
                }
                Some(format!("[{}]", parts.join(", ")))
            }
            Kind::Nested => {
                if !self.nested_attributes {
                    return None;
                }
                let annotation = value.annotation.as_ref()?;
                let printed = self.arguments(&arguments(&annotation.items), false)?;
                Some(format!("new {}({printed})", annotation.name))
            }
        }
    }

    fn key(&self, key: &Value) -> Option<String> {
        match key.kind {
            Kind::String => Some(single_quoted(&key.text)),
            Kind::Identifier => {
                if is_class_constant(&key.text) {
                    return Some(key.text.clone());
                }
                Some(single_quoted(&key.text))
            }
            Kind::Integer => self.expression(key, false),
            _ => None,
        }
    }

    /// Prints `Name` or `Name(arguments)`.
    pub fn attribute(&self, name: &str, arguments: &[Argument]) -> Option<String> {
        if arguments.is_empty() {
            return Some(name.to_string());
        }
        Some(format!("{name}({})", self.arguments(arguments, true)?))
    }

    /// Prints one top-level argument value.
    pub fn printed(&self, argument: &Argument) -> Option<String> {
        if !argument.printed.is_empty() {
            return Some(argument.printed.clone());
        }
        self.expression(&argument.value, true)
    }

    fn arguments(&self, arguments: &[Argument], top_level: bool) -> Option<String> {
        let mut parts = std::vec::Vec::with_capacity(arguments.len());
        for argument in arguments {
            let mut printed = if argument.printed.is_empty() {
                self.expression(&argument.value, top_level)?
            } else {
                argument.printed.clone()
            };
            if !argument.name.is_empty() {
                printed = format!("{}: {printed}", argument.name);
            }
            parts.push(printed);
        }
        Some(parts.join(", "))
    }
}

/// Whether a bare word names a class constant, `Foo::BAR`.
fn is_class_constant(word: &str) -> bool {
    let Some((class, constant)) = word.split_once("::") else {
        return false;
    };
    let is_identifier = |text: &str| {
        text.starts_with(|character: char| character.is_ascii_alphabetic() || character == '_')
            && text
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || character == '_')
    };
    let class_name = class.strip_prefix('\\').unwrap_or(class);
    !class.is_empty() && class_name.split('\\').all(is_identifier) && is_identifier(constant)
}

/// Prints a numeric string, `[+-]?([0-9]+(\.[0-9]*)?|\.[0-9]+)`, as the int or float PHP casts it to.
fn numeric_string(text: &str) -> Option<String> {
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    let (whole, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
    let digits = |part: &str| part.bytes().all(|byte| byte.is_ascii_digit());
    let has_point = unsigned.contains('.');
    let valid = digits(whole)
        && digits(fraction)
        && if whole.is_empty() {
            has_point && !fraction.is_empty()
        } else {
            true
        };
    if !valid {
        return None;
    }
    let number: f64 = text.parse().ok()?;
    #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
    if number == (number as i64) as f64 {
        return Some((number as i64).to_string());
    }
    Some(number.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_read_arguments_across_lines() {
        let doc = parse("/**\n * @Route(\n *     \"/path\",\n *     name=\"action\"\n * ) kept\n * @var int\n */")
            .expect("a docblock");
        let tags = doc.tags();
        assert_eq!(tags.len(), 2);
        let route = &tags[0];
        let annotation = route.annotation.as_ref().expect("an annotation");
        assert_eq!(annotation.items.len(), 2);
        assert_eq!(route.end_line, 4);
        assert_eq!(route.trailing, "kept");
        assert_eq!(annotation.items[1].key_name(), Some("name"));
    }

    #[test]
    fn tags_reject_single_quotes() {
        let tags = parse("/**\n * @Foo('/')\n */").expect("a docblock").tags();
        assert_eq!(tags.len(), 1);
        assert_eq!(tags[0].annotation, None);
    }

    #[test]
    fn quoting() {
        let cases = [
            (r"\MyApp\To::callback", r"'\MyApp\To::callback'"),
            (r"ends with \", r"'ends with \\'"),
            ("it's", r"'it\'s'"),
        ];
        for (input, expected) in cases {
            assert_eq!(single_quoted(input), expected, "{input}");
        }
        assert_eq!(double_quoted(r#"a\b "c" $d"#), r#""a\\b \"c\" \$d""#);
    }

    #[test]
    fn append_groups_moves_docblock_above_attribute() {
        let source = "<?php\nclass Foo\n{\n    /**\n     * @test\n     */\n    public function testA() {}\n}\n";
        let expected = "<?php\nclass Foo\n{\n    /**\n     * @test\n     */\n    #[\\Bar(1)]\n    \
            public function testA() {}\n}\n";
        let arena = Arena::new();
        let config = Config {
            version: Some(Version::new(8, 3)),
        };
        let mut root = parse_php(&arena, source.as_bytes(), config)
            .expect("version")
            .root
            .expect("root");
        super::super::nodewalk::inspect_mut(&mut root, &mut |node| {
            if matches!(node, Node::StmtClassMethod(_)) {
                assert!(doc_comment(node).is_some());
                let group = parse_attribute(&arena, r"\Bar(1)").expect("an attribute");
                append_groups(&arena, node, vec![group]);
                return false;
            }
            true
        });
        let mut printer = php_parser::visitor::printer::Printer::new(std::vec::Vec::new());
        printer.print(&root).expect("print");
        assert_eq!(String::from_utf8(printer.into_inner()).expect("utf-8"), expected);
    }
}
