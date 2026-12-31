//! Turns configured Doctrine-style docblock annotations into PHP attributes, a port of Rector's
//! AnnotationToAttributeRector. `@ORM\Column(type="string")` becomes `#[ORM\Column(type: 'string')]` on a class,
//! interface, property, parameter, method or function; a tag configured to take its value as the argument
//! (Behat's `@When some step`) becomes `#[\Behat\Step\When('some step')]`. Requires PHP 8.0+, and 8.1+ for a nested
//! annotation, which becomes a `new` expression.
//!
//! The configuration is trusted that the attribute class exists and is an attribute. Moving an annotation spelled
//! through a `use ... as` alias to a renamed class rewrites the import, as Rector does, only when every mention of
//! the alias in the file is such an annotation; otherwise the annotation stays.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{IntoNode, Name, Node, Vec as ArenaVec};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolve_names;
use serde_json::Value;

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docclass::{self, Imports};
use rustor_base::rule::internal::doctrineannotation::{self, Argument, Item, Kind, Renderer, Replacement, Tag};
use rustor_base::rule::internal::nodeutil::{name_part, node_id, text};
use rustor_base::rule::internal::nodewalk::{comment_text, inspect, inspect_mut, leading_token};

const ANNOTATION_TO_ATTRIBUTE_CLASS: &str = "Rector\\Php80\\ValueObject\\AnnotationToAttribute";
const ROUTE_CLASS: &str = "Symfony\\Component\\Routing\\Annotation\\Route";

#[derive(Clone)]
struct Conversion {
    tag: String,
    attribute_class: String,
    class_reference_fields: Vec<String>,
    use_value_as_argument: bool,
}

/// Converts the configured annotations.
#[derive(Default)]
pub struct AnnotationToAttribute {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
    signatures: Option<Arc<Collector>>,
    conversions: Vec<Conversion>,
}

impl AnnotationToAttribute {
    /// Reads attribute constructors declared in the scanned files, to fold unknown named arguments into an
    /// `$options` parameter, and skips a scanned class not marked #[Attribute].
    pub fn with_registry(
        php_version: Option<Version>,
        class_registry: Option<Arc<Registry>>,
        signatures: Option<Arc<Collector>>,
    ) -> Self {
        AnnotationToAttribute {
            php_version,
            class_registry,
            signatures,
            conversions: Vec::new(),
        }
    }

    /// Reads AnnotationToAttribute objects.
    pub fn configure(&mut self, configuration: &str) -> Result<(), String> {
        let items: Vec<Value> = serde_json::from_str(configuration).map_err(|error| error.to_string())?;
        self.conversions.clear();
        for item in &items {
            let field = |name: &str| item.get(name).and_then(Value::as_str).unwrap_or_default();
            if field("@class") != ANNOTATION_TO_ATTRIBUTE_CLASS {
                return Err(format!("unsupported configuration {:?}", field("@class")));
            }
            let tag = field("tag");
            if tag.is_empty() {
                return Err("annotation to attribute without a tag".to_string());
            }
            let attribute_class = match field("attributeClass") {
                "" => tag,
                attribute_class => attribute_class,
            };
            let class_reference_fields = item
                .get("classReferenceFields")
                .and_then(Value::as_array)
                .map(|fields| fields.iter().filter_map(Value::as_str).map(str::to_string).collect())
                .unwrap_or_default();
            self.conversions.push(Conversion {
                tag: tag.strip_prefix('\\').unwrap_or(tag).to_string(),
                attribute_class: attribute_class
                    .strip_prefix('\\')
                    .unwrap_or(attribute_class)
                    .to_string(),
                class_reference_fields,
                use_value_as_argument: item
                    .get("useValueAsAttributeArgument")
                    .and_then(Value::as_bool)
                    .unwrap_or_default(),
            });
        }
        // an annotation already renamed to the attribute class converts too
        for configured in self.conversions.clone() {
            if configured.attribute_class != configured.tag {
                self.conversions.push(Conversion {
                    tag: configured.attribute_class.clone(),
                    ..configured
                });
            }
        }
        Ok(())
    }
}

/// One attribute group to write, and the alias rename its name is spelled through, with that short name.
struct GroupText {
    text: String,
    attribute_class: String,
    rename: Option<(String, String)>,
}

/// The rewrite of one node: its new doc comment and the attribute groups it gains.
struct Converted {
    doc_index: usize,
    comment: String,
    groups: Vec<GroupText>,
}

impl Rule for AnnotationToAttribute {
    fn name(&self) -> &'static str {
        "annotation-to-attribute"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self.conversions.is_empty()
            || self
                .php_version
                .is_some_and(|version| version.less(&Version::new(8, 0)))
        {
            return false;
        }
        let arena = context.arena;
        let imports = docclass::collect(root);
        let renderer = Renderer {
            nested_attributes: self
                .php_version
                .is_none_or(|version| !version.less(&Version::new(8, 1))),
        };

        let mut renames = self.plan_alias_renames(root, &imports, renderer);
        let mut conversions: HashMap<usize, Converted> = HashMap::new();
        inspect(root, &mut |node| {
            if let Some(converted) = self.convert(node, &imports, renderer, &renames)
                && converted
                    .groups
                    .iter()
                    .all(|group| doctrineannotation::parse_attribute(arena, &group.text).is_some())
            {
                for group in &converted.groups {
                    if let Some((key, _)) = &group.rename
                        && let Some(rename) = renames.get_mut(key)
                    {
                        rename.converted += 1;
                    }
                }
                conversions.insert(node_id(node), converted);
            }
            true
        });
        if conversions.is_empty() {
            return false;
        }

        let mut changed = false;
        let uses: HashMap<usize, String> = renames
            .values()
            .filter(|rename| rename.converted == rename.planned)
            .map(|rename| (rename.use_key, rename.new_import.clone()))
            .collect();
        inspect_mut(root, &mut |node| {
            if let Some(converted) = conversions.remove(&node_id(node)) {
                let mut groups = Vec::with_capacity(converted.groups.len());
                for group in converted.groups {
                    let mut group_text = group.text;
                    // should one annotation through the alias have stayed, the import stays and the attributes
                    // spell their class fully qualified instead
                    if let Some((key, short_name)) = &group.rename
                        && let Some(rename) = renames.get(key)
                        && rename.converted != rename.planned
                    {
                        let rest = short_name.split_once('\\').map_or("", |(_, rest)| rest);
                        group_text = format!("\\{}\\{rest}{}", rename.new_import, &group_text[short_name.len()..]);
                    }
                    let Some(parsed) = doctrineannotation::parse_attribute(arena, &group_text) else {
                        return true;
                    };
                    // the attribute is already there, next to the annotation
                    if !doctrineannotation::has_equal_attribute(node, &group.attribute_class, &parsed) {
                        groups.push(parsed);
                    }
                }
                doctrineannotation::update_doc_comment(arena, node, converted.doc_index, &converted.comment);
                doctrineannotation::append_groups(arena, node, groups);
                changed = true;
                return true;
            }
            if let Some(new_import) = uses.get(&node_id(node))
                && let Node::StmtUse(use_node) = node
            {
                let leading = use_node
                    .r#use
                    .as_ref()
                    .and_then(leading_token)
                    .and_then(|token| token.free_floating);
                let mut parts = ArenaVec::new_in(arena);
                for (index, segment) in new_import.split('\\').enumerate() {
                    parts.push(name_part(arena, segment, if index == 0 { leading } else { None }));
                }
                use_node.r#use = Some(
                    Name {
                        parts: Some(parts),
                        ..Default::default()
                    }
                    .node(arena),
                );
                changed = true;
            }
            true
        });
        if changed {
            // the rules after this one read the names of the new attributes
            resolve_names(arena, root);
        }
        changed
    }
}

impl AnnotationToAttribute {
    fn convert(
        &self,
        node: &Node<'_>,
        imports: &Imports,
        renderer: Renderer,
        renames: &HashMap<String, AliasRename>,
    ) -> Option<Converted> {
        let (doc_index, comment) = doctrineannotation::doc_comment(node)?;
        let doc = doctrineannotation::parse(&doctrineannotation::multi_line(comment))?;

        let mut doctrine_groups = Vec::new();
        let mut generic_groups = Vec::new();
        let mut doctrine_replacements = Vec::new();
        let mut generic_replacements = Vec::new();
        let mut doctrine_valid = true;
        for tag in doc.tags() {
            if let Some(conversion) = self.match_generic(&tag) {
                let (text, lines) = generic_attribute(conversion, &tag);
                generic_groups.push(GroupText {
                    text,
                    attribute_class: conversion.attribute_class.clone(),
                    rename: None,
                });
                generic_replacements.push(Replacement {
                    start_line: tag.start_line,
                    end_line: tag.description_end_line,
                    lines,
                });
                continue;
            }
            let Some(annotation) = &tag.annotation else {
                continue;
            };
            let Some(conversion) = self.match_doctrine(&tag, imports) else {
                continue;
            };
            if self.is_plain_class(&conversion.attribute_class) {
                continue;
            }
            let Some((text, rename)) = self.doctrine_attribute(conversion, &tag, imports, renderer, renames) else {
                // Rector drops every annotation of the node once one cannot convert
                if doctrineannotation::has_nested(&annotation.items) && !renderer.nested_attributes {
                    doctrine_valid = false;
                }
                continue;
            };
            doctrine_groups.push(GroupText {
                text,
                attribute_class: conversion.attribute_class.clone(),
                rename,
            });
            doctrine_replacements.push(Replacement {
                start_line: tag.start_line,
                end_line: tag.end_line,
                lines: doctrineannotation::trailing_lines(&tag),
            });
        }
        if !doctrine_valid {
            doctrine_groups.clear();
            doctrine_replacements.clear();
        }

        doctrine_groups.extend(generic_groups);
        if doctrine_groups.is_empty() {
            return None;
        }
        doctrine_replacements.extend(generic_replacements);
        Some(Converted {
            doc_index,
            comment: doctrineannotation::restore_one_line(comment, doc.rewrite(&doctrine_replacements)),
            groups: doctrine_groups,
        })
    }

    /// Whether the scanned files declare the class without #[Attribute], which Rector does not convert to.
    fn is_plain_class(&self, attribute_class: &str) -> bool {
        self.signatures
            .as_ref()
            .and_then(|signatures| signatures.is_attribute_class(attribute_class))
            == Some(false)
    }

    /// The conversion for an annotation spelled as the tag or resolving to it.
    fn match_doctrine(&self, tag: &Tag, imports: &Imports) -> Option<&Conversion> {
        let resolved = imports.resolve(&tag.name);
        self.conversions.iter().find(|candidate| {
            !candidate.use_value_as_argument
                && (tag.name == candidate.tag || resolved.as_deref() == Some(candidate.tag.as_str()))
        })
    }

    /// The value-as-argument conversion for a plain tag.
    fn match_generic(&self, tag: &Tag) -> Option<&Conversion> {
        if tag.name.contains('\\') {
            return None;
        }
        self.conversions
            .iter()
            .find(|candidate| candidate.use_value_as_argument && candidate.tag.eq_ignore_ascii_case(&tag.name))
    }

    /// Renders the attribute of an annotation, and the alias rename it is spelled through, if any.
    fn doctrine_attribute(
        &self,
        conversion: &Conversion,
        tag: &Tag,
        imports: &Imports,
        renderer: Renderer,
        renames: &HashMap<String, AliasRename>,
    ) -> Option<(String, Option<(String, String)>)> {
        let mut name = tag.name.clone();
        let mut rename = None;
        if conversion.attribute_class != conversion.tag {
            name = format!("\\{}", conversion.attribute_class);
            // Rector rewrites the `use ... as` import here; this port does when nothing else reads the alias, and
            // leaves the tag alone otherwise
            if imports.is_explicit_alias(&tag.name) {
                let first = tag.name.split('\\').next().unwrap_or_default().to_lowercase();
                let planned = renames.get(&first)?;
                let short_name = planned
                    .attribute_import(conversion)
                    .map(|(_, short_name)| short_name)
                    .unwrap_or_default();
                name.clone_from(&short_name);
                rename = Some((first, short_name));
            }
        }

        let annotation = tag.annotation.as_ref()?;
        let items = if conversion.attribute_class == ROUTE_CLASS {
            with_silent_key(&annotation.items, "path")
        } else {
            annotation.items.clone()
        };
        let mut arguments = doctrineannotation::arguments(&items);
        for argument in &mut arguments {
            decorate(argument, conversion);
        }
        let mut arguments = self.fold_options(arguments, &conversion.attribute_class, renderer)?;
        if conversion.attribute_class == "Sensio\\Bundle\\FrameworkExtraBundle\\Configuration\\ParamConverter"
            && let Some(first) = arguments.first_mut()
        {
            first.name.clear();
        }
        let text = renderer.attribute(&name, &arguments)?;
        Some((text, rename))
    }

    /// Moves named arguments the attribute constructor does not declare into its `$options` array, when the
    /// constructor is known and takes one.
    fn fold_options(
        &self,
        arguments: Vec<Argument>,
        attribute_class: &str,
        renderer: Renderer,
    ) -> Option<Vec<Argument>> {
        let Some(registry) = &self.class_registry else {
            return Some(arguments);
        };
        let Some(parameter_names) = registry.lookup_method_parameter_names(attribute_class, "__construct") else {
            return Some(arguments);
        };
        if !parameter_names.iter().any(|name| name == "$options") {
            return Some(arguments);
        }

        let mut kept = Vec::new();
        let mut options = Vec::new();
        for argument in &arguments {
            if argument.name.is_empty()
                || argument.name == "options"
                || parameter_names
                    .iter()
                    .any(|name| *name == format!("${}", argument.name))
            {
                kept.push(argument.clone());
                continue;
            }
            let printed = renderer.printed(argument)?;
            options.push(format!(
                "{} => {printed}",
                doctrineannotation::single_quoted(&argument.name)
            ));
        }
        if options.is_empty() {
            return Some(arguments);
        }
        // an explicit options argument would need merging
        if kept.iter().any(|argument| argument.name == "options") {
            return Some(arguments);
        }
        kept.push(Argument {
            name: "options".to_string(),
            value: arguments[0].value.clone(),
            printed: format!("[{}]", options.join(", ")),
        });
        Some(kept)
    }

    /// Finds the explicit aliases every reference to which is an annotation the rule converts to a class sharing
    /// the alias's new import, so rewriting the import breaks nothing: no code name, other tag or comment mentions
    /// the alias.
    fn plan_alias_renames(
        &self,
        root: &Node<'_>,
        imports: &Imports,
        renderer: Renderer,
    ) -> HashMap<String, AliasRename> {
        let mut renames = aliased_uses(root);
        if renames.is_empty() {
            return renames;
        }

        inspect(root, &mut |node| {
            match node {
                Node::StmtUseList(_) | Node::StmtGroupUseList(_) => return false,
                Node::Name(name) => {
                    if let Some([Node::NamePart(part), ..]) = name.parts.as_deref()
                        && let Some(rename) = renames.get_mut(&text(part.value).to_lowercase())
                    {
                        rename.broken = true;
                    }
                }
                _ => {}
            }
            let Some((_, comment)) = doctrineannotation::doc_comment(node) else {
                return true;
            };
            let Some(doc) = doctrineannotation::parse(comment) else {
                return true;
            };
            for tag in doc.tags() {
                let first = tag.name.split('\\').next().unwrap_or_default().to_lowercase();
                let Some(rename) = renames.get_mut(&first) else {
                    continue;
                };
                let conversion = self.match_doctrine(&tag, imports);
                let Some(conversion) = conversion.filter(|conversion| {
                    tag.annotation.is_some()
                        && !self.is_plain_class(&conversion.attribute_class)
                        && conversion.attribute_class != conversion.tag
                }) else {
                    rename.broken = true;
                    continue;
                };
                if tag
                    .annotation
                    .as_ref()
                    .is_some_and(|annotation| doctrineannotation::has_nested(&annotation.items))
                    && !renderer.nested_attributes
                {
                    rename.broken = true;
                    continue;
                }
                let new_import = rename.attribute_import(conversion).map(|(new_import, _)| new_import);
                match new_import {
                    Some(new_import) if rename.new_import.is_empty() || rename.new_import == new_import => {
                        rename.new_import = new_import;
                        rename.planned += 1;
                    }
                    _ => rename.broken = true,
                }
            }
            true
        });

        // every mention of the alias in a comment has to be one of those tags
        let comments = comment_text(root);
        renames.retain(|_, rename| {
            !rename.broken && rename.planned > 0 && alias_mentions(&comments, &rename.alias) == rename.planned
        });
        renames
    }
}

/// Counts the mentions of `alias\` in the text, case-insensitively, each at the start or after a character that is
/// not a word character, a backslash or `$`.
fn alias_mentions(text: &str, alias: &str) -> usize {
    let haystack = text.to_ascii_lowercase();
    let needle = format!("{}\\", alias.to_ascii_lowercase());
    let bytes = haystack.as_bytes();
    let mut count = 0;
    let mut from = 0;
    while let Some(found) = haystack[from..].find(&needle) {
        let start = from + found;
        let boundary = start == 0 || {
            let previous = bytes[start - 1];
            !(previous.is_ascii_alphanumeric() || matches!(previous, b'_' | b'\\' | b'$'))
        };
        if boundary {
            count += 1;
            from = start + needle.len();
        } else {
            from = start + 1;
        }
    }
    count
}

/// The `use ... as Alias` import Rector rewrites to point at the attribute namespace once every annotation spelled
/// through the alias becomes an attribute spelled through it too.
struct AliasRename {
    use_key: usize,
    alias: String,
    use_name: String,
    new_import: String,
    /// The annotations the rename serves, and those that did become attributes.
    planned: usize,
    converted: usize,
    broken: bool,
}

impl AliasRename {
    /// Follows Rector's UseAliasNameMatcher: the annotation and the attribute class must have as many namespace
    /// parts, the import takes the attribute's leading parts the old import had, and the alias spells the rest.
    fn attribute_import(&self, conversion: &Conversion) -> Option<(String, String)> {
        let annotation_parts: Vec<&str> = conversion.tag.split('\\').collect();
        let attribute_parts: Vec<&str> = conversion.attribute_class.split('\\').collect();
        let import_part_count = self.use_name.matches('\\').count() + 1;
        if annotation_parts.len() != attribute_parts.len() || import_part_count >= attribute_parts.len() {
            return None;
        }
        let new_import = attribute_parts[..import_part_count].join("\\");
        let short_name = format!("{}\\{}", self.alias, attribute_parts[import_part_count..].join("\\"));
        Some((new_import, short_name))
    }
}

/// Maps each lowercased explicit alias of a plain class import to its use.
fn aliased_uses(root: &Node<'_>) -> HashMap<String, AliasRename> {
    let mut renames = HashMap::new();
    let mut duplicated = Vec::new();
    inspect(root, &mut |node| match node {
        Node::StmtGroupUseList(_) => false,
        Node::StmtUseList(list) => {
            if list.r#type.is_some() {
                return false;
            }
            for entry in list.uses.iter().flatten() {
                let Node::StmtUse(use_node) = entry else {
                    continue;
                };
                if use_node.r#type.is_some() {
                    continue;
                }
                let (Some(Node::Identifier(alias)), Some(Node::Name(name))) = (&use_node.alias, &use_node.r#use) else {
                    continue;
                };
                let alias = text(alias.value);
                let key = alias.to_lowercase();
                let use_name = name
                    .parts
                    .iter()
                    .flatten()
                    .filter_map(|part| match part {
                        Node::NamePart(part) => Some(text(part.value)),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\\");
                let rename = AliasRename {
                    use_key: node_id(entry),
                    alias: alias.to_string(),
                    use_name,
                    new_import: String::new(),
                    planned: 0,
                    converted: 0,
                    broken: false,
                };
                if renames.insert(key.clone(), rename).is_some() {
                    duplicated.push(key);
                }
            }
            false
        }
        _ => true,
    });
    for key in duplicated {
        renames.remove(&key);
    }
    renames
}

fn with_silent_key(items: &[Item], silent_key: &str) -> Vec<Item> {
    let mut keyed = items.to_vec();
    if let Some(item) = keyed.iter_mut().find(|item| item.key.is_none()) {
        let mut key = item.value.clone();
        key.kind = Kind::Identifier;
        key.text = silent_key.to_string();
        key.items.clear();
        key.annotation = None;
        item.key = Some(Box::new(key));
    }
    keyed
}

/// Applies Rector's per-argument adjustments: a class reference field becomes `\Foo::class`, Doctrine's nullable
/// string a bool, and OpenApi's example keeps its numeric string.
fn decorate(argument: &mut Argument, conversion: &Conversion) {
    let value = &argument.value;
    if value.kind != Kind::String && value.kind != Kind::Identifier {
        return;
    }
    let is_string = value.kind == Kind::String || !value.text.contains("::");
    if !is_string {
        return;
    }
    for field in &conversion.class_reference_fields {
        if argument.name == *field && !value.text.is_empty() {
            argument.printed = format!("\\{}::class", value.text.strip_prefix('\\').unwrap_or(&value.text));
            return;
        }
    }
    if conversion.attribute_class == "Doctrine\\ORM\\Mapping\\Column"
        && argument.name == "nullable"
        && (value.text == "true" || value.text == "false")
    {
        argument.printed = value.text.clone();
        return;
    }
    if conversion.attribute_class == "OpenApi\\Attributes\\Property" && argument.name == "example" {
        argument.printed = doctrineannotation::string_literal(&value.text, true);
    }
}

/// Builds the attribute of a value-as-argument tag and the docblock lines its description leaves, following
/// Rector's AttributeValueResolver: a trailing backslash joins the next line, and the lines after the value stay
/// as prose.
fn generic_attribute(conversion: &Conversion, tag: &Tag) -> (String, Vec<String>) {
    let mut description = tag.description.clone();
    if description.starts_with('(')
        && let Some(end) = closing_parenthesis(&description)
    {
        let rest = description[end..].trim().to_string();
        description.truncate(end);
        if !rest.is_empty() {
            description = format!("{description}\n{rest}");
        }
    }

    let mut value = description.clone();
    let mut comment = Vec::new();
    if description.contains('\n') {
        let mut keep_joining = true;
        let mut previous_end_slash = false;
        value.clear();
        for (index, line) in description.split('\n').enumerate() {
            if keep_joining {
                value.push_str(line.trim_end_matches('\\'));
            }
            if line.ends_with('\\') {
                previous_end_slash = true;
                continue;
            }
            if !previous_end_slash && index > 0 {
                comment.push(line.to_string());
            }
            keep_joining = false;
        }
    }
    while comment.first().is_some_and(String::is_empty) {
        comment.remove(0);
    }

    let mut text = format!("\\{}", conversion.attribute_class);
    if !value.is_empty() {
        text = format!("{text}({})", doctrineannotation::single_quoted(&value));
    }
    (text, comment)
}

/// The offset after the parenthesis closing the one text opens with, skipping quoted strings.
fn closing_parenthesis(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut depth = 0;
    let mut quote = None;
    let mut index = 0;
    while index < bytes.len() {
        let character = bytes[index];
        if let Some(open) = quote {
            if character == b'\\' {
                index += 1;
            } else if character == open {
                quote = None;
            }
            index += 1;
            continue;
        }
        match character {
            b'"' | b'\'' => quote = Some(character),
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(index + 1);
                }
            }
            _ => {}
        }
        index += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use php_parser::visitor::nsresolver::resolved_name;
    use rustor_base::testing::{assert_rule, with_root};

    /// Stands in for attribute classes declared in another scanned file.
    const SOURCES: &str = r"<?php
namespace Source;
#[\Attribute]
final class ConstraintWithOptions { public function __construct(?int $min = null, ?int $max = null, ?array $options = null) {} }
final class NotAnAttribute {}
";

    const CONFIGURATION: &str = r#"[
	{"@class": "Rector\\Php80\\ValueObject\\AnnotationToAttribute", "tag": "Symfony\\Component\\Routing\\Annotation\\Route", "attributeClass": null, "classReferenceFields": [], "useValueAsAttributeArgument": false},
	{"@class": "Rector\\Php80\\ValueObject\\AnnotationToAttribute", "tag": "Doctrine\\ORM\\Mapping\\Entity", "attributeClass": null, "classReferenceFields": ["repositoryClass"], "useValueAsAttributeArgument": false},
	{"@class": "Rector\\Php80\\ValueObject\\AnnotationToAttribute", "tag": "Doctrine\\ORM\\Mapping\\Column", "attributeClass": null, "classReferenceFields": [], "useValueAsAttributeArgument": false},
	{"@class": "Rector\\Php80\\ValueObject\\AnnotationToAttribute", "tag": "Source\\GenericAnnotation", "attributeClass": null, "classReferenceFields": [], "useValueAsAttributeArgument": false},
	{"@class": "Rector\\Php80\\ValueObject\\AnnotationToAttribute", "tag": "Source\\Annotation\\Past", "attributeClass": "Source\\Attribute\\Future", "classReferenceFields": [], "useValueAsAttributeArgument": false},
	{"@class": "Rector\\Php80\\ValueObject\\AnnotationToAttribute", "tag": "Source\\ConstraintWithOptions", "attributeClass": null, "classReferenceFields": [], "useValueAsAttributeArgument": false},
	{"@class": "Rector\\Php80\\ValueObject\\AnnotationToAttribute", "tag": "Source\\NotAnAttribute", "attributeClass": null, "classReferenceFields": [], "useValueAsAttributeArgument": false},
	{"@class": "Rector\\Php80\\ValueObject\\AnnotationToAttribute", "tag": "When", "attributeClass": "Behat\\Step\\When", "classReferenceFields": [], "useValueAsAttributeArgument": true},
	{"@class": "Rector\\Php80\\ValueObject\\AnnotationToAttribute", "tag": "Then", "attributeClass": "Behat\\Step\\Then", "classReferenceFields": [], "useValueAsAttributeArgument": true},
	{"@class": "Rector\\Php80\\ValueObject\\AnnotationToAttribute", "tag": "BeforeScenario", "attributeClass": "Behat\\Hook\\BeforeScenario", "classReferenceFields": [], "useValueAsAttributeArgument": true}
]"#;

    fn rule(php_version: Version) -> AnnotationToAttribute {
        let mut registry = Registry::new();
        with_root(SOURCES, |_, root| registry.collect(root));
        let mut signatures = Collector::new();
        with_root(SOURCES, |_, root| signatures.collect(root));
        let mut rule = AnnotationToAttribute::with_registry(
            Some(php_version),
            Some(Arc::new(registry)),
            Some(Arc::new(signatures)),
        );
        rule.configure(CONFIGURATION).expect("configure");
        rule
    }

    fn check(source: &str, expected: &str) {
        assert_rule(&rule(Version::new(8, 1)), source, expected);
    }

    #[test]
    fn one_line_docblock() {
        check(
            r#"<?php

use Source\GenericAnnotation;

final class OneLine
{
    /** @When */
    public function simpleTag() {}

    /** @GenericAnnotation("value")*/
    public function annotationClass() {}

    /** @GenericAnnotation("value") some text */
    public function textAfter() {}

    /** Some description @GenericAnnotation("value") */
    public function tagInText() {}

    /** @return int */
    public function otherTag() {}
}"#,
            r#"<?php

use Source\GenericAnnotation;

final class OneLine
{
    #[\Behat\Step\When]
    public function simpleTag() {}

    #[GenericAnnotation('value')]
    public function annotationClass() {}

    /** some text */
    #[GenericAnnotation('value')]
    public function textAfter() {}

    /** Some description @GenericAnnotation("value") */
    public function tagInText() {}

    /** @return int */
    public function otherTag() {}
}"#,
        );
    }

    #[test]
    fn resolves_the_names_of_the_attributes_it_adds() {
        let source = "<?php\nuse Doctrine\\ORM\\Mapping as ORM;\n\n/**\n * @ORM\\Entity\n */\nclass Some\n{\n}\n";
        let resolved = with_root(source, |arena, root| {
            let context = FileContext::new(arena, root);
            assert!(rule(Version::new(8, 1)).apply(root, &context));
            let mut resolved = Vec::new();
            inspect(root, &mut |node| {
                if matches!(node, Node::Name(_)) {
                    resolved.extend(resolved_name(node).map(str::to_string));
                }
                true
            });
            resolved
        });
        assert_eq!(resolved, ["Doctrine\\ORM\\Mapping\\Entity"]);
    }

    #[test]
    fn converts_a_route_with_its_silent_path_and_keeps_the_trailing_comment() {
        check(
            r#"<?php
use Symfony\Component\Routing\Annotation\Route;

final class RouteWithTrailingComment
{
    /**
     * @Route("/path", name="action")
     * this comment must be kept
     */
    public function action()
    {
    }
}"#,
            r#"<?php
use Symfony\Component\Routing\Annotation\Route;

final class RouteWithTrailingComment
{
    /**
     * this comment must be kept
     */
    #[Route(path: '/path', name: 'action')]
    public function action()
    {
    }
}"#,
        );
    }

    #[test]
    fn leaves_an_annotation_whose_scanned_class_is_not_marked_attribute() {
        let source = r#"<?php
use Source\NotAnAttribute;

final class SkipNonAttributeClass
{
    /**
     * @NotAnAttribute
     */
    private $value;
}"#;
        check(source, source);
    }

    #[test]
    fn converts_doctrine_mapping_with_a_class_reference_and_a_nullable_string() {
        check(
            r#"<?php
use Doctrine\ORM\Mapping as ORM;

/**
 * @ORM\Entity(repositoryClass="App\Some\Repository")
 */
class NullableBoolValue
{
    /**
     * @ORM\Column(type="bigint", nullable="true")
     */
    private int $stop_ts;
}"#,
            r#"<?php
use Doctrine\ORM\Mapping as ORM;

#[ORM\Entity(repositoryClass: \App\Some\Repository::class)]
class NullableBoolValue
{
    #[ORM\Column(type: 'bigint', nullable: true)]
    private int $stop_ts;
}"#,
        );
    }

    #[test]
    fn converts_nested_arrays_constants_and_numeric_strings() {
        check(
            r#"<?php
namespace Source;

/**
 * @GenericAnnotation(title="sample", route={absolute=true, parameters={id="{id}"}}, limit="100", some={ConstantReference::FIRST_NAME, trailingValue})
 * @GenericAnnotation("is_granted('ROLE_USER')")
 */
final class NestedNestedArrays
{
}"#,
            r#"<?php
namespace Source;

#[GenericAnnotation(title: 'sample', route: ['absolute' => true, 'parameters' => ['id' => '{id}']], limit: 100, some: [ConstantReference::FIRST_NAME, 'trailingValue'])]
#[GenericAnnotation("is_granted('ROLE_USER')")]
final class NestedNestedArrays
{
}"#,
        );
    }

    #[test]
    fn converts_a_nested_annotation_to_new_on_php_8_1() {
        check(
            r#"<?php
namespace Source;

/**
 * @GenericAnnotation(filters={
 *      @GenericAnnotation(some="value"),
 * })
 */
class SqlStatement
{
}"#,
            r#"<?php
namespace Source;

#[GenericAnnotation(filters: [new GenericAnnotation(some: 'value')])]
class SqlStatement
{
}"#,
        );
    }

    #[test]
    fn converts_a_tag_value_to_the_attribute_argument() {
        check(
            r#"<?php
final class WithValueAsArgument
{
    /**
     * @When this value has a ' character
     * @When
     * @Then then :value should \
     * continue here
     */
    public function someStep(): void
    {
    }
}"#,
            r#"<?php
final class WithValueAsArgument
{
    #[\Behat\Step\When('this value has a \' character')]
    #[\Behat\Step\When]
    #[\Behat\Step\Then('then :value should continue here')]
    public function someStep(): void
    {
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_tag_inside_a_tag_value() {
        check(
            r#"<?php
final class HookWithTagFilter
{
    /**
     * @BeforeScenario @database && ~@slow
     * @BeforeScenario @ui
     */
    public function hook(): void
    {
    }

    /**
     * @Then I see @tom in the list
     * @group list
     */
    public function step(): void
    {
    }

    /**
     * @Then I see @tom
     *
     * Added today
     */
    public function prose(): void
    {
    }
}"#,
            r#"<?php
final class HookWithTagFilter
{
    #[\Behat\Hook\BeforeScenario('@database && ~@slow')]
    #[\Behat\Hook\BeforeScenario('@ui')]
    public function hook(): void
    {
    }

    /**
     * @group list
     */
    #[\Behat\Step\Then('I see @tom in the list')]
    public function step(): void
    {
    }

    /**
     * Added today
     */
    #[\Behat\Step\Then('I see @tom')]
    public function prose(): void
    {
    }
}"#,
        );
    }

    #[test]
    fn keeps_the_prose_below_a_tag_value() {
        check(
            r#"<?php
final class DisjointNewline
{
    /**
     * @Then then :value should
     *
     * Unrelated comment
     */
    public function someStep(): void
    {
    }
}"#,
            r#"<?php
final class DisjointNewline
{
    /**
     * Unrelated comment
     */
    #[\Behat\Step\Then('then :value should')]
    public function someStep(): void
    {
    }
}"#,
        );
    }

    #[test]
    fn folds_unknown_named_arguments_into_options_of_a_known_constructor() {
        check(
            r#"<?php
namespace Source;

final class UnknownNamedArgGoesToOptions
{
    /**
     * @ConstraintWithOptions(min=1, max=400, allowEmptyString=true)
     */
    public $description;
}"#,
            r#"<?php
namespace Source;

final class UnknownNamedArgGoesToOptions
{
    #[ConstraintWithOptions(min: 1, max: 400, options: ['allowEmptyString' => true])]
    public $description;
}"#,
        );
    }

    #[test]
    fn converts_a_renamed_annotation_to_the_fully_qualified_attribute() {
        check(
            r#"<?php
namespace Source;

use Source\Annotation\Past;

final class Renamed
{
    /**
     * @Past
     */
    public $value;
}"#,
            r#"<?php
namespace Source;

use Source\Annotation\Past;

final class Renamed
{
    #[\Source\Attribute\Future]
    public $value;
}"#,
        );
    }

    #[test]
    fn rewrites_an_aliased_import_every_mention_of_which_converts() {
        check(
            r#"<?php
use Source\Annotation as OA;

final class AliasUsed
{
    /**
     * @OA\Past
     */
    public $value;
}"#,
            r#"<?php
use Source\Attribute as OA;

final class AliasUsed
{
    #[OA\Future]
    public $value;
}"#,
        );
    }

    #[test]
    fn skips_a_rename_when_code_reads_the_alias_too() {
        let source = r#"<?php
use Source\Annotation as OA;

final class AliasUsed
{
    /**
     * @OA\Past
     */
    public $value = OA\Other::class;
}"#;
        check(source, source);
    }

    #[test]
    fn skips_a_rename_when_another_tag_reads_the_alias_too() {
        let source = r#"<?php
use Source\Annotation as OA;

final class AliasUsed
{
    /**
     * @OA\Past
     * @var OA\Other
     */
    public $value;
}"#;
        check(source, source);
    }

    #[test]
    fn skips_single_quoted_values() {
        let source = r#"<?php
namespace Source;

/**
 * @GenericAnnotation('/')
 */
final class SkipSingleQuotedValue
{
}"#;
        check(source, source);
    }

    #[test]
    fn skips_an_unconfigured_annotation() {
        let source = r#"<?php
namespace Source;

/**
 * @OtherAnnotation(name="x")
 */
final class SkipUnconfigured
{
}"#;
        check(source, source);
    }

    #[test]
    fn skips_nested_annotation_before_php_81() {
        let source = r#"<?php
namespace Source;

/**
 * @GenericAnnotation(filters={@GenericAnnotation(some="value")})
 */
class SqlStatement
{
}"#;
        assert_rule(&rule(Version::new(8, 0)), source, source);
    }

    #[test]
    fn configure_rejects_unknown_value_object() {
        let mut rule = AnnotationToAttribute::default();
        assert!(
            rule.configure(r#"[{"@class": "Rector\\Php80\\ValueObject\\Unknown", "tag": "A"}]"#)
                .is_err()
        );
    }

    #[test]
    fn existing_attribute() {
        check(
            r#"<?php

use Source\GenericAnnotation;

final class ExistingAttribute
{
    /**
     * @GenericAnnotation("value")
     */
    #[GenericAnnotation('value')]
    public function imported() {}

    /**
     * Keep this text
     *
     * @GenericAnnotation("value")
     */
    #[\Source\GenericAnnotation('value')]
    public function fullyQualified() {}

    /**
     * @When
     * @GenericAnnotation("value")
     */
    #[\Behat\Step\When, GenericAnnotation('value')]
    public function grouped() {}

    /**
     * @GenericAnnotation("value")
     */
    #[GenericAnnotation('another value')]
    public function differentArguments() {}

    /**
     * @GenericAnnotation("value")
     */
    #[\Another\GenericAnnotation('value')]
    public function differentClass() {}
}"#,
            r#"<?php

use Source\GenericAnnotation;

final class ExistingAttribute
{
    #[GenericAnnotation('value')]
    public function imported() {}

    /**
     * Keep this text
     */
    #[\Source\GenericAnnotation('value')]
    public function fullyQualified() {}

    #[\Behat\Step\When, GenericAnnotation('value')]
    public function grouped() {}

    #[GenericAnnotation('another value')]
    #[GenericAnnotation('value')]
    public function differentArguments() {}

    #[\Another\GenericAnnotation('value')]
    #[GenericAnnotation('value')]
    public function differentClass() {}
}"#,
        );
    }
}
