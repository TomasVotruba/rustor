//! Reads Doctrine mapping attributes and annotations.

use php_parser::ast::{Argument, Attribute, Node, StmtClass, StmtPropertyList};
use php_parser::visitor::nsresolver::resolved_name;

use super::COLLECTION_CLASS;
use super::doc_type::{doc_comment, split_type};
use crate::rule::internal::docclass::Imports;
use crate::rule::internal::doctrineannotation::{self, Item, Kind};
use crate::rule::internal::nodeutil::identifier_name;

pub const COLUMN_CLASS: &str = "Doctrine\\ORM\\Mapping\\Column";

/// Map a property as a to-many association.
pub const TO_MANY_CLASSES: [&str; 4] = [
    "Doctrine\\ORM\\Mapping\\OneToMany",
    "Doctrine\\ORM\\Mapping\\ManyToMany",
    "Doctrine\\ODM\\MongoDB\\Mapping\\Annotations\\ReferenceMany",
    "Doctrine\\ODM\\MongoDB\\Mapping\\Annotations\\EmbedMany",
];

const TARGET_KEYS: [&str; 2] = ["targetEntity", "targetDocument"];

/// The first attribute among groups naming one of classes.
pub fn attribute<'t, 'a>(groups: Option<&'t [Node<'a>]>, classes: &[&str]) -> Option<&'t Attribute<'a>> {
    groups.unwrap_or_default().iter().find_map(|group| {
        let Node::AttributeGroup(group) = group else {
            return None;
        };
        group.attrs.iter().flatten().find_map(|attribute| match attribute {
            Node::Attribute(attribute) if is_attribute(attribute, classes) => Some(&**attribute),
            _ => None,
        })
    })
}

/// Whether the attribute names one of classes.
pub fn is_attribute(attribute: &Attribute<'_>, classes: &[&str]) -> bool {
    is_one_of(
        attribute.name.as_ref().and_then(resolved_name).unwrap_or_default(),
        classes,
    )
}

/// The argument of an attribute passed by name.
pub fn named_argument<'t, 'a>(attribute: Option<&'t Attribute<'a>>, name: &str) -> Option<&'t Argument<'a>> {
    attribute?.args.iter().flatten().find_map(|argument| match argument {
        Node::Argument(argument) if identifier_name(argument.name.as_ref()) == Some(name) => Some(&**argument),
        _ => None,
    })
}

/// Whether a property carries a to-many association mapping that names its target: an annotation with a string
/// target or none, an attribute with a target argument. A mapping without a target is likely a mapped superclass's.
pub fn is_to_many(list_node: &Node<'_>, list: &StmtPropertyList<'_>, imports: &Imports) -> bool {
    let comment = doc_comment(list_node);
    if !comment.is_empty()
        && let Some(parsed) = doctrineannotation::parse(comment)
    {
        for tag in parsed.tags() {
            if !imports
                .resolve(&tag.name)
                .is_some_and(|resolved| is_one_of(&resolved, &TO_MANY_CLASSES))
            {
                continue;
            }
            return tag
                .annotation
                .as_ref()
                .is_some_and(|annotation| has_string_target(&annotation.items));
        }
    }
    let attribute = attribute(list.attr_groups.as_deref(), &TO_MANY_CLASSES);
    attribute.is_some() && TARGET_KEYS.iter().any(|key| named_argument(attribute, key).is_some())
}

/// Whether an annotation's target is a string, or it names none.
fn has_string_target(items: &[Item]) -> bool {
    for item in items {
        if !item.key_name().is_some_and(|key| is_one_of(key, &TARGET_KEYS)) {
            continue;
        }
        return matches!(item.value.kind, Kind::String | Kind::Identifier);
    }
    true
}

/// Map a class as an ORM entity or embeddable, or an ODM document, as Rector's EntityLikeClassDetector reads them.
pub const ENTITY_LIKE_CLASSES: [&str; 3] = [
    "Doctrine\\ORM\\Mapping\\Entity",
    "Doctrine\\ORM\\Mapping\\Embeddable",
    "Doctrine\\ODM\\MongoDB\\Mapping\\Annotations\\Document",
];

/// Whether a class carries an entity, embeddable or document mapping, as an attribute or an annotation.
pub fn is_entity_like(class_node: &Node<'_>, class: &StmtClass<'_>, imports: &Imports) -> bool {
    attribute(class.attr_groups.as_deref(), &ENTITY_LIKE_CLASSES).is_some()
        || has_annotation(doc_comment(class_node), imports, &ENTITY_LIKE_CLASSES)
}

/// Whether a docblock line opens an annotation naming one of classes.
fn has_annotation(comment: &str, imports: &Imports, classes: &[&str]) -> bool {
    comment.split('\n').any(|line| {
        let text = line.trim();
        let text = text.strip_prefix("/**").unwrap_or(text);
        let text = text.strip_prefix('*').unwrap_or(text).trim();
        annotation_name(text)
            .and_then(|name| imports.resolve(name))
            .is_some_and(|name| is_one_of(&name, classes))
    })
}

/// The name of `^@(\\?[A-Za-z_][A-Za-z0-9_]*(?:\\[A-Za-z_][A-Za-z0-9_]*)*)`.
fn annotation_name(text: &str) -> Option<&str> {
    let rest = text.strip_prefix('@')?;
    let bytes = rest.as_bytes();
    let is_start = |byte: &u8| byte.is_ascii_alphabetic() || *byte == b'_';
    let is_word = |byte: &u8| byte.is_ascii_alphanumeric() || *byte == b'_';
    let mut index = usize::from(bytes.first() == Some(&b'\\'));
    if !bytes.get(index).is_some_and(is_start) {
        return None;
    }
    index += 1;
    while bytes.get(index).is_some_and(is_word) {
        index += 1;
    }
    while bytes.get(index) == Some(&b'\\') && bytes.get(index + 1).is_some_and(is_start) {
        index += 2;
        while bytes.get(index).is_some_and(is_word) {
            index += 1;
        }
    }
    Some(&rest[..index])
}

/// Reads a `Collection<Key, Item>` docblock type and spells it fully qualified; a scalar key or item stays as
/// written.
pub fn qualified_generic_collection(type_text: &str, imports: &Imports) -> Option<String> {
    let (base, arguments) = type_text.split_once('<')?;
    let arguments = arguments.strip_suffix('>')?;
    if !imports
        .resolve(base)
        .is_some_and(|name| name.eq_ignore_ascii_case(COLLECTION_CLASS))
    {
        return None;
    }
    let mut parts = split_type(arguments, b',');
    if parts.len() != 2 {
        return None;
    }
    for part in parts.iter_mut() {
        if matches!(part.to_lowercase().as_str(), "int" | "string" | "array-key") {
            continue;
        }
        *part = format!("\\{}", imports.resolve(part)?);
    }
    Some(format!("\\{COLLECTION_CLASS}<{}, {}>", parts[0], parts[1]))
}

/// Whether the name, a leading separator aside, is one of classes in any casing.
pub fn is_one_of(name: &str, classes: &[&str]) -> bool {
    let name = name.strip_prefix('\\').unwrap_or(name);
    classes.iter().any(|class| name.eq_ignore_ascii_case(class))
}
