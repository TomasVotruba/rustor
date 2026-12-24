//! Reads Doctrine mapping attributes and annotations.

use php_parser::ast::{Argument, Attribute, Node, StmtClass, StmtPropertyList};
use php_parser::visitor::nsresolver::resolved_name;

use super::COLLECTION_CLASS;
use super::doc_type::{doc_comment, split_type};
use crate::classresolver::Registry;
use crate::rule::internal::docclass::Imports;
use crate::rule::internal::doctrineannotation::{self, Item, Kind};
use crate::rule::internal::nodeutil::{identifier_name, text};
use crate::rule::internal::nodewalk::inspect;
use crate::rule::internal::phpstring::decode;

use super::column_collector::ColumnCollector;

pub const COLUMN_CLASS: &str = "Doctrine\\ORM\\Mapping\\Column";
pub const MANY_TO_ONE_CLASS: &str = "Doctrine\\ORM\\Mapping\\ManyToOne";
pub const ONE_TO_ONE_CLASS: &str = "Doctrine\\ORM\\Mapping\\OneToOne";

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
        || has_mapping_annotation(doc_comment(class_node), imports, &ENTITY_LIKE_CLASSES)
}

/// Whether a docblock line opens an annotation naming one of classes.
pub fn has_mapping_annotation(comment: &str, imports: &Imports, classes: &[&str]) -> bool {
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

/// The first annotation with arguments in the node's docblock whose name
/// resolves to one of classes.
pub fn doc_annotation(node: &Node<'_>, imports: &Imports, classes: &[&str]) -> Option<doctrineannotation::Annotation> {
    let (_, comment) = doctrineannotation::doc_comment(node)?;
    let docblock = doctrineannotation::parse(comment)?;
    docblock.tags().into_iter().find_map(|tag| {
        let annotation = tag.annotation?;
        let resolved = imports.resolve(&tag.name)?;
        is_one_of(&resolved, classes).then_some(annotation)
    })
}

/// The annotation argument under key.
pub fn annotation_value<'v>(
    annotation: &'v doctrineannotation::Annotation,
    key: &str,
) -> Option<&'v doctrineannotation::Value> {
    annotation
        .items
        .iter()
        .find(|item| item.key_name() == Some(key))
        .map(|item| &item.value)
}

/// The Doctrine type a property's Column mapping declares: the `type` string
/// of a `#[Column]` attribute, else the `type` of a `@Column` annotation.
pub fn column_type(list_node: &Node<'_>, imports: &Imports) -> Option<String> {
    let Node::StmtPropertyList(list) = list_node else {
        return None;
    };
    if let Some(argument) = named_argument(attribute(list.attr_groups.as_deref(), &[COLUMN_CLASS]), "type")
        && let Some(Node::ScalarString(literal)) = argument.expr.as_ref()
    {
        return decoded(literal.value);
    }
    let annotation = doc_annotation(list_node, imports, &[COLUMN_CLASS])?;
    let value = annotation_value(&annotation, "type")?;
    if !matches!(value.kind, Kind::String | Kind::Identifier) || value.text.contains("::") {
        return None;
    }
    Some(value.text.clone())
}

/// The value of a string literal's raw bytes.
pub(super) fn decoded(raw: Option<&[u8]>) -> Option<String> {
    decode(raw.unwrap_or_default()).map(|(value, _)| String::from_utf8_lossy(&value).into_owned())
}

/// Whether a to-many mapping keys its collection by a field, whose type the
/// target class decides.
pub fn has_index_by(list_node: &Node<'_>) -> bool {
    let Node::StmtPropertyList(list) = list_node else {
        return false;
    };
    if doc_comment(list_node).contains("indexBy") {
        return true;
    }
    let mut found = false;
    for group in list.attr_groups.iter().flatten() {
        inspect(group, &mut |node| {
            if let Node::Argument(argument) = node
                && argument.name.is_some()
                && identifier_name(argument.name.as_ref()) == Some("indexBy")
            {
                found = true;
            }
            !found
        });
    }
    found
}

/// Prints the generic Collection of item_class keyed by key_type.
pub fn keyed_generic_collection(key_type: &str, item_class: &str) -> String {
    format!(
        "\\{COLLECTION_CLASS}<{key_type}, \\{}>",
        item_class.strip_prefix('\\').unwrap_or(item_class)
    )
}

/// Reads the to-many targets and docblock collection types of a file,
/// resolving names against its imports.
pub struct Mapping {
    pub imports: Imports,
}

impl Mapping {
    /// The target class of a to-many docblock annotation, none when the
    /// property has no such annotation. A target that is not a known class is
    /// expanded as Rector's ShortClassExpander does: a known class, else a
    /// known class in the file's namespace, else a `use` import, else a short
    /// name in the file's namespace, else the name as written.
    pub fn to_many_annotation_target(&self, comment: &str, registry: Option<&Registry>) -> Option<String> {
        let docblock = doctrineannotation::parse(comment)?;
        for tag in docblock.tags() {
            let Some(name) = self.imports.resolve(&tag.name) else {
                continue;
            };
            if !is_one_of(&name, &TO_MANY_CLASSES) {
                continue;
            }
            let Some(annotation) = tag.annotation else {
                continue;
            };
            for item in &annotation.items {
                if !item.key_name().is_some_and(|key| is_one_of(key, &TARGET_KEYS)) {
                    continue;
                }
                if matches!(item.value.kind, Kind::String | Kind::Identifier) {
                    let text = &item.value.text;
                    return self.expanded_class(text.strip_suffix("::class").unwrap_or(text), registry);
                }
            }
        }
        None
    }

    /// The target class of a to-many attribute, a `Foo::class` or a string,
    /// when it is a known class.
    pub fn to_many_attribute_target(&self, groups: Option<&[Node<'_>]>, registry: Option<&Registry>) -> Option<String> {
        let attribute = attribute(groups, &TO_MANY_CLASSES)?;
        for argument in attribute.args.iter().flatten() {
            let Node::Argument(argument) = argument else {
                continue;
            };
            if argument.name.is_none()
                || !identifier_name(argument.name.as_ref()).is_some_and(|name| is_one_of(name, &TARGET_KEYS))
            {
                continue;
            }
            return match argument.expr.as_ref() {
                Some(Node::ExprClassConstFetch(fetch)) => {
                    let constant = identifier_name(fetch.r#const.as_ref())?;
                    let class_name = fetch.class.as_ref().and_then(resolved_name)?;
                    if !constant.eq_ignore_ascii_case("class") {
                        return None;
                    }
                    let class_name = class_name.strip_prefix('\\').unwrap_or(class_name);
                    self.known_class(&format!("\\{class_name}"), registry)
                }
                Some(Node::ScalarString(literal)) => {
                    let unescaped = text(literal.value).trim_matches(['\'', '"']).replace("\\\\", "\\");
                    let class_name = unescaped.strip_prefix('\\').unwrap_or(&unescaped);
                    self.known_class(&format!("\\{class_name}"), registry)
                }
                _ => None,
            };
        }
        None
    }

    fn expanded_class(&self, name: &str, registry: Option<&Registry>) -> Option<String> {
        let resolved = self.imports.resolve(name)?;
        if name.starts_with('\\') {
            return Some(resolved);
        }
        if self.imports.known_in(name, registry) {
            return Some(name.to_string());
        }
        // an unknown short name resolves relative to the current namespace, as PHP and Doctrine do
        if self.imports.known_in(&resolved, registry) || self.imports.is_alias(name) || !name.contains('\\') {
            return Some(resolved);
        }
        Some(name.to_string())
    }

    fn known_class(&self, name: &str, registry: Option<&Registry>) -> Option<String> {
        let resolved = self.imports.resolve(name)?;
        self.imports.known_in(&resolved, registry).then_some(resolved)
    }

    /// The field a to-many mapping keys its collection by, from the
    /// annotation, else the attribute.
    pub fn index_by_field(&self, list_node: &Node<'_>) -> Option<String> {
        if let Some(annotation) = doc_annotation(list_node, &self.imports, &TO_MANY_CLASSES)
            && let Some(value) = annotation_value(&annotation, "indexBy")
        {
            return (value.kind == Kind::String).then(|| value.text.clone());
        }
        let Node::StmtPropertyList(list) = list_node else {
            return None;
        };
        let argument = named_argument(attribute(list.attr_groups.as_deref(), &TO_MANY_CLASSES), "indexBy")?;
        let Some(Node::ScalarString(literal)) = argument.expr.as_ref() else {
            return None;
        };
        decoded(literal.value)
    }

    /// Whether a docblock type already spells the collection
    /// [`keyed_generic_collection`] would, an imported short name included.
    pub fn is_generic_collection(&self, type_text: &str, key_type: &str, item_class: &str) -> bool {
        let Some((base, arguments)) = type_text.split_once('<') else {
            return false;
        };
        let Some(arguments) = arguments.strip_suffix('>') else {
            return false;
        };
        let parts = split_type(arguments, b',');
        if parts.len() != 2 || parts[0] != key_type {
            return false;
        }
        match (self.imports.resolve(base), self.imports.resolve(&parts[1])) {
            (Some(base_name), Some(item_name)) => {
                base_name.eq_ignore_ascii_case(COLLECTION_CLASS)
                    && item_name.eq_ignore_ascii_case(item_class.strip_prefix('\\').unwrap_or(item_class))
            }
            _ => false,
        }
    }

    /// The class of a `Foo[]` member of a docblock type.
    pub fn array_item_class(&self, type_text: &str, registry: Option<&Registry>) -> Option<String> {
        split_type(type_text, b'|')
            .iter()
            .find_map(|member| member.strip_suffix("[]").map(str::to_string))
            .and_then(|item| self.known_class(&item, registry))
    }

    /// The key type of a to-many collection: int, or for one indexed by a
    /// field, int for an integer column of the target class and string for a
    /// string, ascii_string, guid or text one, or one of no type on a native
    /// `string` property. Any other or unknown column fails.
    pub fn index_key_type(
        &self,
        list_node: &Node<'_>,
        columns: Option<&ColumnCollector>,
        target: &str,
    ) -> Option<&'static str> {
        if !has_index_by(list_node) {
            return Some("int");
        }
        let field = self.index_by_field(list_node)?;
        match columns?.column_type(target, &field)?.as_str() {
            "integer" | "smallint" => Some("int"),
            "string" | "ascii_string" | "guid" | "text" => Some("string"),
            _ => None,
        }
    }
}

/// Whether a property's Column mapping admits null, as Rector reads it: the `nullable` of a `#[Column]`
/// attribute, else of a `@Column` annotation; a column mapped without saying so counts as nullable.
pub fn is_nullable_column(list_node: &Node<'_>, imports: &Imports) -> bool {
    let Node::StmtPropertyList(list) = list_node else {
        return true;
    };
    if let Some(argument) = named_argument(attribute(list.attr_groups.as_deref(), &[COLUMN_CLASS]), "nullable") {
        return argument
            .expr
            .as_ref()
            .is_some_and(|expr| crate::rule::internal::funccall::is_constant(expr, "true"));
    }
    let Some(annotation) = doc_annotation(list_node, imports, &[COLUMN_CLASS]) else {
        return true;
    };
    annotation_value(&annotation, "nullable")
        .is_none_or(|value| value.kind == Kind::Bool && value.text.eq_ignore_ascii_case("true"))
}
