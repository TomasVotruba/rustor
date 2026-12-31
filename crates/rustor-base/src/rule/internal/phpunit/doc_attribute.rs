use php_parser::ast::{Arena, Node, StmtClassMethod};
use php_parser::visitor::printer::{Printer, PrinterState};

use crate::rule::internal::doctrineannotation::{self, Docblock, Replacement, Tag};
use crate::rule::internal::nodeutil::name_text;

/// Where PHPUnit 10+ declares its attributes.
pub const ATTRIBUTES_NAMESPACE: &str = "PHPUnit\\Framework\\Attributes\\";

/// The multi-line docblock of a node taking attributes, split into tags, with
/// the tags picked for removal.
#[derive(Debug, Clone)]
pub struct DocTags {
    pub list: std::vec::Vec<Tag>,
    doc: Docblock,
    doc_index: usize,
    removed: std::vec::Vec<Replacement>,
}

impl DocTags {
    /// Reads the docblock of a class, method or other node taking attributes.
    pub fn read(node: &Node<'_>) -> Option<Self> {
        let (doc_index, comment) = doctrineannotation::doc_comment(node)?;
        let mut comment = comment.to_string();
        // a `**/` closer reads as `*/`
        let trimmed = comment.trim_end_matches(['*', '/']);
        if comment.ends_with("**/") && trimmed.trim_end_matches([' ', '\t']).ends_with('\n') {
            comment = format!("{trimmed}*/");
        }
        // a one-line `/** @tag value */` reads as the multi-line form, which
        // goes as a whole once its tag is removed
        if let Some(inner) = comment.strip_prefix("/**")
            && !comment.contains('\n')
            && let Some(inner) = inner.strip_suffix("*/")
        {
            comment = format!("/**\n * {}\n */", inner.trim());
        }
        let doc = doctrineannotation::parse(&comment)?;
        Some(DocTags {
            list: doc.tags(),
            doc,
            doc_index,
            removed: std::vec::Vec::new(),
        })
    }

    /// The tags spelled with the name.
    pub fn named(&self, name: &str) -> std::vec::Vec<&Tag> {
        self.list.iter().filter(|tag| tag.name == name).collect()
    }

    /// Picks a tag, with the lines its value spans, for removal.
    pub fn remove(&mut self, tag: &Tag) {
        self.removed.push(Replacement {
            start_line: tag.start_line,
            end_line: tag.description_end_line,
            lines: std::vec::Vec::new(),
        });
    }

    /// Writes the docblock of node, the one it was read from, without the
    /// removed tags, dropping it when nothing is left.
    pub fn write<'a>(&mut self, arena: &'a Arena, node: &mut Node<'a>) {
        if self.removed.is_empty() {
            return;
        }
        let rewritten = self.doc.rewrite(&self.removed);
        doctrineannotation::update_doc_comment(arena, node, self.doc_index, &rewritten);
        self.removed.clear();
    }
}

/// The first word of a tag value, which may go on with prose on the lines below.
pub fn first_word(tag: &Tag) -> Option<&str> {
    tag.description.split_whitespace().next()
}

/// The value of a tag, failing when it spans more than one line or is empty.
pub fn one_line_value(tag: &Tag) -> Option<&str> {
    let value = tag.description.as_str();
    (!value.is_empty() && !value.contains('\n')).then_some(value)
}

/// Parses `\Foo(...)` texts into attribute groups, failing when any does not parse.
pub fn parse_attributes<'a>(arena: &'a Arena, texts: &[impl AsRef<str>]) -> Option<std::vec::Vec<Node<'a>>> {
    texts
        .iter()
        .map(|text| doctrineannotation::parse_attribute(arena, text.as_ref()))
        .collect()
}

/// Puts each group on its own line after the node's attributes, leaving out the attributes the node already has.
pub fn append_attributes<'a>(arena: &'a Arena, node: &mut Node<'a>, groups: std::vec::Vec<Node<'a>>) {
    let added = groups
        .into_iter()
        .filter(|group| !doctrineannotation::has_equal_attribute(node, &group_class(group), group))
        .collect();
    doctrineannotation::append_groups(arena, node, added);
}

/// Like [`append_attributes`], one by one, so an attribute given twice is added once.
pub fn append_unique_attributes<'a>(arena: &'a Arena, node: &mut Node<'a>, groups: std::vec::Vec<Node<'a>>) {
    for group in groups {
        append_attributes(arena, node, vec![group]);
    }
}

/// The class of the first attribute of a parsed group, as written.
fn group_class(group: &Node<'_>) -> String {
    match group {
        Node::AttributeGroup(group) => match group.attrs.as_deref().and_then(<[_]>::first) {
            Some(Node::Attribute(attribute)) => attribute.name.as_ref().map(name_text).unwrap_or_default(),
            _ => String::new(),
        },
        _ => String::new(),
    }
}

/// Prints `\PHPUnit\Framework\Attributes\Name(arguments)`.
pub fn attribute(name: &str, arguments: &[impl AsRef<str>]) -> String {
    let text = format!("\\{ATTRIBUTES_NAMESPACE}{name}");
    if arguments.is_empty() {
        return text;
    }
    let arguments: std::vec::Vec<&str> = arguments.iter().map(AsRef::as_ref).collect();
    format!("{text}({})", arguments.join(", "))
}

/// Prints a docblock string the way Rector's attribute mappers do: an unquoted
/// `Foo::BAR` as a class constant fetch, anything else as a string, its
/// surrounding double quotes dropped.
pub fn attribute_value(value: &str) -> String {
    if value.contains("::") && !value.starts_with('"') {
        let (class, constant) = value.split_once("::").unwrap_or_default();
        if !class.is_empty()
            && !constant.contains("::")
            && is_class_name(class.trim_start_matches('\\'))
            && is_identifier(constant)
        {
            return value.to_string();
        }
        return doctrineannotation::single_quoted(value);
    }
    let value = if value.starts_with('"') && value.ends_with('"') {
        value.trim_matches('"')
    } else {
        value
    };
    doctrineannotation::string_literal(value, true)
}

/// Prints a string as Rector's plain String_ node prints it.
pub fn quoted_string(value: &str) -> String {
    doctrineannotation::single_quoted(value)
}

/// Whether a method carries the attribute by its short name, spelled short or
/// fully qualified, without resolving imports.
pub fn has_short_named_attribute(method: &StmtClassMethod<'_>, short_name: &str) -> bool {
    attribute_texts(method.attr_groups.as_deref().unwrap_or_default())
        .iter()
        .any(|text| {
            let name = text.split('(').next().unwrap_or_default();
            let name = name.rsplit('\\').next().unwrap_or_default();
            name.trim().eq_ignore_ascii_case(short_name)
        })
}

/// Prints each attribute of the groups, without its `#[` `]`.
pub fn attribute_texts(groups: &[Node<'_>]) -> std::vec::Vec<String> {
    let mut texts = std::vec::Vec::new();
    for group in groups {
        let Node::AttributeGroup(group) = group else {
            continue;
        };
        for attribute in group.attrs.iter().flatten() {
            let mut printer = Printer::new(std::vec::Vec::new()).with_state(PrinterState::Php);
            if printer.print(attribute).is_err() {
                continue;
            }
            texts.push(String::from_utf8_lossy(&printer.into_inner()).trim().to_string());
        }
    }
    texts
}

/// `[A-Za-z_][A-Za-z0-9_]*(\\[A-Za-z_][A-Za-z0-9_]*)*`
fn is_class_name(name: &str) -> bool {
    name.split('\\').all(is_identifier)
}

/// `[A-Za-z_][A-Za-z0-9_]*`
fn is_identifier(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

#[cfg(test)]
mod tests {
    use php_parser::ast::Node;

    use super::{DocTags, append_attributes, attribute, attribute_value, first_word, parse_attributes};
    use crate::testing::{print, with_root};

    #[test]
    fn prints_attribute_values() {
        assert_eq!(attribute_value("Foo::BAR"), "Foo::BAR");
        assert_eq!(attribute_value(r"\Foo\Bar::BAZ"), r"\Foo\Bar::BAZ");
        assert_eq!(attribute_value("Foo::bar()"), "'Foo::bar()'");
        assert_eq!(attribute_value("\"quoted\""), "'quoted'");
        assert_eq!(attribute_value("it's"), "\"it's\"");
        assert_eq!(
            attribute("Group", &["'one'"]),
            r"\PHPUnit\Framework\Attributes\Group('one')"
        );
        assert_eq!(attribute("Test", &[] as &[&str]), r"\PHPUnit\Framework\Attributes\Test");
    }

    #[test]
    fn moves_a_tag_to_an_attribute() {
        let source = "<?php
class FooTest extends TestCase
{
    /**
     * @group slow
     */
    public function test() {}
}
";
        let expected = "<?php
class FooTest extends TestCase
{
    #[\\PHPUnit\\Framework\\Attributes\\Group('slow')]
    public function test() {}
}
";
        let printed = with_root(source, |arena, root| {
            let Node::Root(file) = root else { panic!("root") };
            let Some(Node::StmtClass(class)) = file.stmts.as_deref_mut().and_then(|stmts| stmts.first_mut()) else {
                panic!("class");
            };
            let method = class
                .stmts
                .as_deref_mut()
                .and_then(|stmts| stmts.first_mut())
                .expect("method");
            let mut doc_tags = DocTags::read(method).expect("docblock");
            let tag = doc_tags.named("group")[0].clone();
            let group = first_word(&tag).expect("value").to_string();
            doc_tags.remove(&tag);
            doc_tags.write(arena, method);
            let groups = parse_attributes(arena, &[attribute("Group", &[attribute_value(&group)])]).expect("parsed");
            append_attributes(arena, method, groups);
            print(root)
        });
        assert_eq!(printed, expected);
    }
}
