//! Reads docblock tag types: the type text of a tag and its union or intersection members.

use std::collections::HashSet;

use php_parser::ast::{Arena, Node};
use php_parser::token::Token;

use crate::rule::internal::docblock::{self, parse_tag_line};
use crate::rule::internal::nodewalk::leading_token;
use crate::rule::internal::tokens;

/// The doc comment ahead of a node, empty when it has none.
pub fn doc_comment<'a>(node: &Node<'a>) -> &'a str {
    docblock::doc_comment(leading_token(node)).map_or("", |(_, comment)| comment)
}

/// The type of the first tag named tag_name in the doc comment on carrier, a generic spanning spaces included; a
/// non-empty variable picks the `@param` naming it. Empty when there is no such tag.
pub fn tag_type(carrier: Option<&Token<'_>>, tag_name: &str, variable: &str) -> String {
    let Some((_, comment)) = docblock::doc_comment(carrier) else {
        return String::new();
    };
    comment
        .split('\n')
        .filter_map(parse_tag_line)
        .find(|tag| tag.name == tag_name && (variable.is_empty() || tag.variable_name() == variable))
        .map(|tag| tag.r#type)
        .unwrap_or_default()
}

/// The type of the first `@var` tag in the doc comment on carrier, empty when none.
pub fn var_tag_type(carrier: Option<&Token<'_>>) -> String {
    tag_type(carrier, "@var", "")
}

/// Splits a docblock type on a separator outside brackets.
pub fn split_type(type_text: &str, separator: u8) -> Vec<String> {
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut start = 0;
    for (index, byte) in type_text.bytes().enumerate() {
        match byte {
            b'<' | b'(' | b'{' | b'[' => depth += 1,
            b'>' | b')' | b'}' | b']' => depth -= 1,
            _ if byte == separator && depth == 0 => {
                parts.push(type_text[start..index].trim().to_string());
                start = index + 1;
            }
            _ => {}
        }
    }
    parts.push(type_text[start..].trim().to_string());
    parts
}

/// Drops parentheses wrapping a whole docblock type.
pub fn unwrap_parentheses(type_text: &str) -> &str {
    let mut type_text = type_text.trim();
    while type_text.len() >= 2 && type_text.starts_with('(') && type_text.ends_with(')') {
        let inner = &type_text[1..type_text.len() - 1];
        if !balanced(inner) {
            break;
        }
        type_text = inner.trim();
    }
    type_text
}

/// The shape of a docblock type node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocTypeKind {
    Identifier,
    Generic,
    Union,
    Intersection,
    Nullable,
    Array,
}

/// A docblock type read the way PHPStan's phpdoc parser shapes it: an identifier, `Name<A, B>`, `A|B`, `A&B`, `?A` or
/// `A[]`. Raw keeps the source text, so a node nothing changed prints as written; a rule that changes a node clears
/// its raw.
#[derive(Debug, Clone, PartialEq)]
pub struct DocType {
    pub kind: DocTypeKind,
    /// The identifier of an Identifier, and of the base of a Generic.
    pub name: String,
    /// The generic arguments, the union or intersection members, or the single inner type of Nullable and Array.
    pub types: Vec<DocType>,
    pub raw: String,
}

impl DocType {
    /// Reads a docblock type, none for anything outside the shapes DocType models, such as array shapes or
    /// callables.
    pub fn parse(text: &str) -> Option<DocType> {
        let mut parser = DocTypeParser {
            text,
            tokens: doc_type_tokens(text),
            position: 0,
        };
        let parsed = parser.union()?;
        (parser.position == parser.tokens.len()).then_some(parsed)
    }

    /// An identifier node that prints as name.
    pub fn identifier(name: &str) -> DocType {
        DocType {
            kind: DocTypeKind::Identifier,
            name: name.to_string(),
            types: Vec::new(),
            raw: String::new(),
        }
    }

    /// `name<arguments>`.
    pub fn generic(name: &str, arguments: Vec<DocType>) -> DocType {
        DocType {
            kind: DocTypeKind::Generic,
            name: name.to_string(),
            types: arguments,
            raw: String::new(),
        }
    }

    /// Whether the node is the identifier name, compared as written.
    pub fn is_identifier(&self, name: &str) -> bool {
        self.kind == DocTypeKind::Identifier && self.name == name
    }

    /// The type as PHPStan prints it back after reading it: every class name fully qualified with a leading
    /// separator. Lowercase names are taken as builtin types and kept. None when a class name does not resolve.
    pub fn fully_qualify(&self, imports: &crate::rule::internal::docclass::Imports) -> Option<DocType> {
        let mut name = self.name.clone();
        if matches!(self.kind, DocTypeKind::Identifier | DocTypeKind::Generic)
            && (name.starts_with('\\') || name.starts_with(|first: char| first.is_ascii_uppercase()))
        {
            name = format!("\\{}", imports.resolve(&self.name)?);
        }
        let types = self
            .types
            .iter()
            .map(|member| member.fully_qualify(imports))
            .collect::<Option<Vec<_>>>()?;
        Some(DocType {
            kind: self.kind,
            name,
            types,
            raw: String::new(),
        })
    }

    fn is_pristine(&self) -> bool {
        !self.raw.is_empty() && self.types.iter().all(DocType::is_pristine)
    }
}

impl std::fmt::Display for DocType {
    /// Prints the type, keeping the source text of every untouched node and printing a changed one as PHPStan's
    /// printer does.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.is_pristine() {
            return formatter.write_str(&self.raw);
        }
        let parts: Vec<String> = self.types.iter().map(DocType::to_string).collect();
        match self.kind {
            DocTypeKind::Generic => write!(formatter, "{}<{}>", self.name, parts.join(", ")),
            DocTypeKind::Union => formatter.write_str(&parts.join("|")),
            DocTypeKind::Intersection => formatter.write_str(&parts.join("&")),
            DocTypeKind::Nullable => write!(formatter, "?{}", parts[0]),
            DocTypeKind::Array => {
                if matches!(self.types[0].kind, DocTypeKind::Union | DocTypeKind::Intersection) {
                    write!(formatter, "({})[]", parts[0])
                } else {
                    write!(formatter, "{}[]", parts[0])
                }
            }
            DocTypeKind::Identifier => formatter.write_str(&self.name),
        }
    }
}

/// Splits a docblock type into the tokens of
/// `\\?[A-Za-z_][A-Za-z0-9_\-]*(?:\\[A-Za-z_][A-Za-z0-9_]*)*|[0-9]+|\[\]|[<>,|&?()]|\s+|.`, whitespace left out.
fn doc_type_tokens(text: &str) -> Vec<(usize, usize)> {
    let bytes = text.as_bytes();
    let is_start = |byte: u8| byte.is_ascii_alphabetic() || byte == b'_';
    let is_word = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    let is_space = |byte: u8| matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | b'\x0c');
    let mut tokens = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        let start = index;
        let byte = bytes[index];
        let name_start = if byte == b'\\' { index + 1 } else { index };
        if bytes.get(name_start).is_some_and(|&first| is_start(first)) {
            index = name_start + 1;
            while bytes.get(index).is_some_and(|&next| is_word(next) || next == b'-') {
                index += 1;
            }
            while bytes.get(index) == Some(&b'\\') && bytes.get(index + 1).is_some_and(|&next| is_start(next)) {
                index += 2;
                while bytes.get(index).is_some_and(|&next| is_word(next)) {
                    index += 1;
                }
            }
        } else if byte.is_ascii_digit() {
            while bytes.get(index).is_some_and(u8::is_ascii_digit) {
                index += 1;
            }
        } else if byte == b'[' && bytes.get(index + 1) == Some(&b']') {
            index += 2;
        } else if is_space(byte) {
            while bytes.get(index).is_some_and(|&next| is_space(next)) {
                index += 1;
            }
            continue;
        } else {
            let character = text[index..].chars().next().unwrap_or_default();
            index += character.len_utf8().max(1);
            if character.is_whitespace() {
                continue;
            }
        }
        tokens.push((start, index));
    }
    tokens
}

struct DocTypeParser<'s> {
    text: &'s str,
    tokens: Vec<(usize, usize)>,
    position: usize,
}

impl DocTypeParser<'_> {
    fn peek(&self) -> &str {
        self.tokens
            .get(self.position)
            .map_or("", |&(start, end)| &self.text[start..end])
    }

    fn start(&self) -> usize {
        self.tokens
            .get(self.position)
            .map_or(self.text.len(), |&(start, _)| start)
    }

    fn raw_from(&self, start: usize) -> String {
        self.text[start..self.tokens[self.position - 1].1].to_string()
    }

    fn union(&mut self) -> Option<DocType> {
        self.list(DocTypeKind::Union, "|", Self::intersection)
    }

    fn intersection(&mut self) -> Option<DocType> {
        self.list(DocTypeKind::Intersection, "&", Self::postfix)
    }

    fn list(
        &mut self,
        kind: DocTypeKind,
        separator: &str,
        member: fn(&mut Self) -> Option<DocType>,
    ) -> Option<DocType> {
        let start = self.start();
        let first = member(self)?;
        if self.peek() != separator {
            return Some(first);
        }
        let mut members = vec![first];
        while self.peek() == separator {
            self.position += 1;
            members.push(member(self)?);
        }
        Some(DocType {
            kind,
            name: String::new(),
            types: members,
            raw: self.raw_from(start),
        })
    }

    fn postfix(&mut self) -> Option<DocType> {
        let start = self.start();
        let mut atom = self.atom()?;
        while self.peek() == "[]" {
            self.position += 1;
            atom = DocType {
                kind: DocTypeKind::Array,
                name: String::new(),
                types: vec![atom],
                raw: self.raw_from(start),
            };
        }
        Some(atom)
    }

    fn atom(&mut self) -> Option<DocType> {
        let start = self.start();
        let current = self.peek().to_string();
        if current == "?" {
            self.position += 1;
            let inner = self.postfix()?;
            return Some(DocType {
                kind: DocTypeKind::Nullable,
                name: String::new(),
                types: vec![inner],
                raw: self.raw_from(start),
            });
        }
        if current == "(" {
            self.position += 1;
            let inner = self.union()?;
            if self.peek() != ")" {
                return None;
            }
            self.position += 1;
            return Some(inner);
        }
        if !is_doc_identifier(&current) {
            return None;
        }
        self.position += 1;
        if self.peek() != "<" {
            return Some(DocType {
                kind: DocTypeKind::Identifier,
                raw: current.clone(),
                name: current,
                types: Vec::new(),
            });
        }
        self.position += 1;
        let mut arguments = Vec::new();
        loop {
            arguments.push(self.union()?);
            if self.peek() == "," {
                self.position += 1;
                continue;
            }
            break;
        }
        if self.peek() != ">" {
            return None;
        }
        self.position += 1;
        Some(DocType {
            kind: DocTypeKind::Generic,
            name: current,
            types: arguments,
            raw: self.raw_from(start),
        })
    }
}

fn is_doc_identifier(text: &str) -> bool {
    text.bytes()
        .next()
        .is_some_and(|first| first == b'\\' || first == b'_' || first.is_ascii_alphanumeric())
}

/// One typed tag of a docblock with its parsed type. A rule changes the type in place, or swaps it for a new node,
/// and reports the change.
pub struct DocTag {
    pub name: String,
    pub variable: String,
    pub r#type: DocType,
    /// Set for the first tag of its name in the docblock, the one PHPStan reads for `@var` and `@return`.
    pub first: bool,
}

/// Hands each `@param`, `@return` and `@var` tag of the doc comment on carrier to rewrite, and writes back the type
/// of every tag it reports changed. A tag whose type DocType cannot model is passed over.
pub fn rewrite_doc_tags<'a>(
    arena: &'a Arena,
    carrier: &mut &'a Token<'a>,
    rewrite: &mut dyn FnMut(&mut DocTag) -> bool,
) -> bool {
    let Some((doc_index, comment)) = docblock::doc_comment(Some(carrier)) else {
        return false;
    };
    let Some(new_comment) = rewrite_doc_comment(comment, rewrite) else {
        return false;
    };
    let mut trivia = carrier.free_floating.unwrap_or_default().to_vec();
    trivia[doc_index] = *tokens::with_value(arena, &trivia[doc_index], &new_comment);
    *carrier = tokens::with_trivia(arena, carrier, Some(arena.alloc_slice_copy(&trivia)));
    true
}

/// [`rewrite_doc_tags`] over the text of a doc comment, giving the comment with the changed types written back; none
/// when nothing changed.
pub fn rewrite_doc_comment(comment: &str, rewrite: &mut dyn FnMut(&mut DocTag) -> bool) -> Option<String> {
    let mut lines: Vec<String> = comment.split('\n').map(str::to_string).collect();
    let mut seen = HashSet::new();
    let mut changed = false;
    for line in lines.iter_mut() {
        let Some(parsed_tag) = parse_tag_line(line) else {
            continue;
        };
        if parsed_tag.r#type.is_empty() || !matches!(parsed_tag.name.as_str(), "@param" | "@return" | "@var") {
            continue;
        }
        let first = seen.insert(parsed_tag.name.clone());
        // a closing `*/` sharing the line is not part of the type
        let type_text = parsed_tag.r#type.strip_suffix("*/").unwrap_or(&parsed_tag.r#type);
        let Some(doc_type) = DocType::parse(type_text) else {
            continue;
        };
        let mut tag = DocTag {
            name: parsed_tag.name.clone(),
            variable: parsed_tag.variable_name().to_string(),
            r#type: doc_type,
            first,
        };
        if !rewrite(&mut tag) {
            continue;
        }
        let Some(new_line) = replace_type_text(line, &parsed_tag.name, type_text, &tag.r#type.to_string()) else {
            continue;
        };
        if new_line != *line {
            *line = new_line;
            changed = true;
        }
    }
    changed.then(|| lines.join("\n"))
}

fn replace_type_text(line: &str, tag_name: &str, old_type: &str, new_type: &str) -> Option<String> {
    let tag_end = line.find(tag_name)? + tag_name.len();
    let type_index = line[tag_end..].find(old_type)? + tag_end;
    Some(format!(
        "{}{new_type}{}",
        &line[..type_index],
        &line[type_index + old_type.len()..]
    ))
}

fn balanced(text: &str) -> bool {
    let mut depth = 0i32;
    for byte in text.bytes() {
        match byte {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            _ => {}
        }
    }
    depth == 0
}

#[cfg(test)]
mod tests {
    use super::{DocType, split_type, unwrap_parentheses};

    #[test]
    fn prints_untouched_types_as_written() {
        for text in [
            "Collection<int,string>",
            "ArrayCollection|string[]",
            "?iterable<AnyEntity>",
            "(int|string)[]",
            "array<int, Collection<int, Foo>>|null",
        ] {
            let doc_type = DocType::parse(text).expect("parses");
            assert_eq!(doc_type.to_string(), text);
        }
    }

    #[test]
    fn reprints_changed_nodes() {
        let mut doc_type = DocType::parse("Collection<string>|array<int,string>").expect("parses");
        let generic = &mut doc_type.types[0];
        generic.types.insert(0, DocType::identifier("int"));
        generic.raw.clear();
        assert_eq!(doc_type.to_string(), "Collection<int, string>|array<int,string>");
    }

    #[test]
    fn rejects_shapes() {
        assert!(DocType::parse("array{id: int}").is_none());
    }

    #[test]
    fn splits_types() {
        let parts = split_type("Collection<int, Item>|array<string, int>|null", b'|');
        assert_eq!(parts, ["Collection<int, Item>", "array<string, int>", "null"]);
        assert_eq!(unwrap_parentheses("(A&B)"), "A&B");
        assert_eq!(unwrap_parentheses("(A)|(B)"), "(A)|(B)");
    }
}
