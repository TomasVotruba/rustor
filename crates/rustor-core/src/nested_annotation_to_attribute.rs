//! Unwraps configured Doctrine annotations that nest others into one
//! attribute each - port of Rector's NestedAnnotationToAttributeRector.
//! `@ORM\Table(name="a", indexes={@ORM\Index(name="b")})` becomes
//! `#[ORM\Table(name: 'a')]` and `#[ORM\Index(name: 'b')]`. Requires PHP
//! 8.0+; an annotation that keeps another nested value needs 8.1+.

use php_parser::ast::Node;
use php_parser::version::Version;
use serde_json::Value as Json;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docclass::{self, Imports};
use rustor_base::rule::internal::doctrineannotation::{self, Item, Kind, Renderer, Replacement, Tag, Value};
use rustor_base::rule::internal::nodewalk::inspect_mut;

const NESTED_ANNOTATION_TO_ATTRIBUTE_CLASS: &str = "Rector\\Php80\\ValueObject\\NestedAnnotationToAttribute";
const ANNOTATION_PROPERTY_TO_ATTRIBUTE_CLASS: &str = "Rector\\Php80\\ValueObject\\AnnotationPropertyToAttributeClass";

#[derive(Debug, Clone)]
struct PropertyClass {
    attribute_class: String,
    /// The annotation property holding the nested annotations, empty when
    /// they sit in the annotation's bare list.
    property: String,
    needs_fully_qualified: bool,
}

#[derive(Debug, Clone)]
struct Nesting {
    tag: String,
    remove_original: bool,
    properties: std::vec::Vec<PropertyClass>,
}

impl Nesting {
    /// Whether the nested annotations sit under named properties.
    fn explicit(&self) -> bool {
        self.properties.iter().any(|property| !property.property.is_empty())
    }
}

/// Unwraps nested Doctrine annotations into attributes.
#[derive(Default)]
pub struct NestedAnnotationToAttribute {
    pub php_version: Option<Version>,
    nestings: std::vec::Vec<Nesting>,
}

impl NestedAnnotationToAttribute {
    pub fn new(php_version: Option<Version>) -> Self {
        NestedAnnotationToAttribute {
            php_version,
            nestings: std::vec::Vec::new(),
        }
    }

    /// Reads NestedAnnotationToAttribute objects.
    pub fn configure(&mut self, configuration: &str) -> Result<(), String> {
        let items: std::vec::Vec<Json> = serde_json::from_str(configuration).map_err(|error| error.to_string())?;
        let mut nestings = std::vec::Vec::new();
        for item in &items {
            if string_field(item, "@class") != NESTED_ANNOTATION_TO_ATTRIBUTE_CLASS {
                return Err(format!("unsupported configuration {:?}", string_field(item, "@class")));
            }
            let tag = string_field(item, "tag");
            let mut configured = Nesting {
                tag: tag.strip_prefix('\\').unwrap_or(tag).to_string(),
                remove_original: field(item, "removeOriginal").and_then(Json::as_bool).unwrap_or(false),
                properties: std::vec::Vec::new(),
            };
            let properties = field(item, "annotationPropertiesToAttributeClasses")
                .and_then(Json::as_array)
                .map(std::vec::Vec::as_slice)
                .unwrap_or_default();
            for property in properties {
                let attribute_class = string_field(property, "attributeClass");
                if string_field(property, "@class") != ANNOTATION_PROPERTY_TO_ATTRIBUTE_CLASS
                    || attribute_class.is_empty()
                {
                    return Err(format!("unsupported annotation property {property}"));
                }
                configured.properties.push(PropertyClass {
                    attribute_class: attribute_class
                        .strip_prefix('\\')
                        .unwrap_or(attribute_class)
                        .to_string(),
                    property: string_field(property, "annotationProperty").to_string(),
                    needs_fully_qualified: field(property, "doesNeedNewImport")
                        .and_then(Json::as_bool)
                        .unwrap_or(false),
                });
            }
            if configured.tag.is_empty() || configured.properties.is_empty() {
                return Err(format!("incomplete nested annotation to attribute {item}"));
            }
            nestings.push(configured);
        }
        self.nestings = nestings;
        Ok(())
    }

    /// The nesting configured for the tag, or for one of the classes it nests.
    fn matching(&self, resolved: &str) -> Option<&Nesting> {
        self.nestings.iter().find(|configured| {
            configured
                .properties
                .iter()
                .any(|property| property.attribute_class == resolved)
                || configured.tag == resolved
        })
    }

    /// The attribute group texts replacing the matching tags of a docblock,
    /// and the lines they span.
    fn plan(&self, comment: &str, imports: &Imports, renderer: Renderer) -> Option<(String, std::vec::Vec<String>)> {
        let doc = doctrineannotation::parse(comment)?;
        let mut texts: std::vec::Vec<String> = std::vec::Vec::new();
        let mut replacements = std::vec::Vec::new();
        for tag in doc.tags() {
            if tag.annotation.is_none() {
                // arguments that could not be read may hold the tags below as
                // nested annotations
                if tag.description.starts_with('(') {
                    break;
                }
                continue;
            }
            let Some(resolved) = imports.resolve(&tag.name) else {
                continue;
            };
            let Some(configured) = self.matching(&resolved) else {
                continue;
            };
            let Some(groups) = groups_of(&tag, configured, renderer) else {
                continue;
            };
            for group in groups {
                if !texts.contains(&group) {
                    texts.push(group);
                }
            }
            replacements.push(Replacement {
                start_line: tag.start_line,
                end_line: tag.end_line,
                lines: std::vec::Vec::new(),
            });
        }
        if replacements.is_empty() {
            return None;
        }
        Some((doc.rewrite(&replacements), texts))
    }
}

impl Rule for NestedAnnotationToAttribute {
    fn name(&self) -> &'static str {
        "nested-annotation-to-attribute"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self.nestings.is_empty()
            || self
                .php_version
                .is_some_and(|version| version.less(&Version::new(8, 0)))
        {
            return false;
        }
        let imports = docclass::collect(root);
        let renderer = Renderer {
            nested_attributes: self
                .php_version
                .is_none_or(|version| !version.less(&Version::new(8, 1))),
        };
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Some((doc_index, comment)) = doctrineannotation::doc_comment(node) else {
                return true;
            };
            let Some((rewritten, texts)) = self.plan(comment, &imports, renderer) else {
                return true;
            };
            let mut groups = std::vec::Vec::with_capacity(texts.len());
            for text in &texts {
                let Some(group) = doctrineannotation::parse_attribute(arena, text) else {
                    return true;
                };
                groups.push(group);
            }
            doctrineannotation::update_doc_comment(arena, node, doc_index, &rewritten);
            doctrineannotation::append_groups(arena, node, groups);
            changed = true;
            true
        });
        changed
    }
}

/// The outer attribute, unless dropped, followed by one per nested
/// annotation.
fn groups_of(tag: &Tag, configured: &Nesting, renderer: Renderer) -> Option<std::vec::Vec<String>> {
    let annotation = tag.annotation.as_ref()?;
    let mut groups = std::vec::Vec::new();
    if !configured.remove_original {
        let kept: std::vec::Vec<Item> = annotation
            .items
            .iter()
            .filter(|item| !is_nesting_property(item, configured))
            .cloned()
            .collect();
        groups.push(renderer.attribute(&tag.name, &doctrineannotation::arguments(&kept))?);
    }

    if configured.explicit() {
        for property in &configured.properties {
            let Some(item) = annotation
                .items
                .iter()
                .find(|item| item.key_name() == Some(property.property.as_str()))
            else {
                continue;
            };
            groups.extend(nested_groups(&item.value, property, renderer)?);
        }
        return Some(groups);
    }

    let property = configured.properties.first()?;
    for item in &annotation.items {
        if item.value.kind != Kind::Array {
            continue;
        }
        for nested_item in &item.value.items {
            if nested_item.value.kind != Kind::Nested {
                continue;
            }
            let nested = nested_item.value.annotation.as_ref()?;
            groups.push(renderer.attribute(
                &aliased_name(&tag.name, property),
                &doctrineannotation::arguments(&nested.items),
            )?);
        }
    }
    Some(groups)
}

fn nested_groups(value: &Value, property: &PropertyClass, renderer: Renderer) -> Option<std::vec::Vec<String>> {
    if value.kind != Kind::Array {
        return None;
    }
    let mut groups = std::vec::Vec::new();
    for item in &value.items {
        if item.value.kind != Kind::Nested {
            return None;
        }
        let nested = item.value.annotation.as_ref()?;
        let mut name = aliased_name(&nested.name, property);
        if property.needs_fully_qualified && !name.contains('\\') {
            name = format!("\\{}", property.attribute_class);
        }
        groups.push(renderer.attribute(&name, &doctrineannotation::arguments(&nested.items))?);
    }
    Some(groups)
}

/// Spells the nested attribute class as Rector does: through the `ORM`
/// alias, by its short name when the annotation used one, or fully
/// qualified.
fn aliased_name(annotation_name: &str, property: &PropertyClass) -> String {
    let class = &property.attribute_class;
    let short_name = class.rsplit('\\').next().unwrap_or(class);
    if annotation_name.starts_with("ORM") {
        return format!("ORM\\{short_name}");
    }
    if !annotation_name.contains('\\') {
        return short_name.to_string();
    }
    format!("\\{class}")
}

fn is_nesting_property(item: &Item, configured: &Nesting) -> bool {
    let Some(name) = item.key_name() else {
        return false;
    };
    configured
        .properties
        .iter()
        .any(|property| !property.property.is_empty() && property.property == name)
}

/// A JSON object field, its key matched case-insensitively as Go's decoder
/// does.
fn field<'v>(item: &'v Json, name: &str) -> Option<&'v Json> {
    item.as_object()?
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value)
}

fn string_field<'v>(item: &'v Json, name: &str) -> &'v str {
    field(item, name).and_then(Json::as_str).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    const CONFIGURATION: &str = r#"[
	{"@class": "Rector\\Php80\\ValueObject\\NestedAnnotationToAttribute", "tag": "Doctrine\\ORM\\Mapping\\JoinTable", "removeOriginal": false, "annotationPropertiesToAttributeClasses": [
		{"@class": "Rector\\Php80\\ValueObject\\AnnotationPropertyToAttributeClass", "attributeClass": "Doctrine\\ORM\\Mapping\\JoinColumn", "annotationProperty": "joinColumns", "doesNeedNewImport": false},
		{"@class": "Rector\\Php80\\ValueObject\\AnnotationPropertyToAttributeClass", "attributeClass": "Doctrine\\ORM\\Mapping\\InverseJoinColumn", "annotationProperty": "inverseJoinColumns", "doesNeedNewImport": true}
	]},
	{"@class": "Rector\\Php80\\ValueObject\\NestedAnnotationToAttribute", "tag": "Doctrine\\ORM\\Mapping\\Table", "removeOriginal": false, "annotationPropertiesToAttributeClasses": [
		{"@class": "Rector\\Php80\\ValueObject\\AnnotationPropertyToAttributeClass", "attributeClass": "Doctrine\\ORM\\Mapping\\Index", "annotationProperty": "indexes", "doesNeedNewImport": false},
		{"@class": "Rector\\Php80\\ValueObject\\AnnotationPropertyToAttributeClass", "attributeClass": "Doctrine\\ORM\\Mapping\\UniqueConstraint", "annotationProperty": "uniqueConstraints", "doesNeedNewImport": false}
	]},
	{"@class": "Rector\\Php80\\ValueObject\\NestedAnnotationToAttribute", "tag": "Doctrine\\ORM\\Mapping\\JoinColumns", "removeOriginal": true, "annotationPropertiesToAttributeClasses": [
		{"@class": "Rector\\Php80\\ValueObject\\AnnotationPropertyToAttributeClass", "attributeClass": "Doctrine\\ORM\\Mapping\\JoinColumn", "annotationProperty": null, "doesNeedNewImport": false}
	]}
]"#;

    fn check(source: &str, expected: &str) {
        let mut rule = NestedAnnotationToAttribute::new(Some(Version::new(8, 1)));
        rule.configure(CONFIGURATION).expect("configuration");
        assert_rule(&rule, source, expected);
    }

    fn unchanged(source: &str) {
        check(source, source);
    }

    #[test]
    fn unwraps_table_indexes_and_unique_constraints() {
        check(
            "<?php\nuse Doctrine\\ORM\\Mapping as ORM;\n\n/**\n * @ORM\\Table(name=\"user_account_role\",\n *     uniqueConstraints={\n *          @ORM\\UniqueConstraint(name=\"second\"),\n *      },\n *     indexes={\n *          @ORM\\Index(name=\"some_name\")\n *     }\n * )\n */\nclass DoctrineTable\n{\n}",
            "<?php\nuse Doctrine\\ORM\\Mapping as ORM;\n\n#[ORM\\Table(name: 'user_account_role')]\n#[ORM\\Index(name: 'some_name')]\n#[ORM\\UniqueConstraint(name: 'second')]\nclass DoctrineTable\n{\n}",
        );
    }

    #[test]
    fn unwraps_join_columns_and_drops_the_wrapper() {
        check(
            "<?php\nuse Doctrine\\ORM\\Mapping as ORM;\n\nfinal class DoctrineNestedJoinColumns\n{\n    /**\n     * @ORM\\JoinColumns({\n     *   @ORM\\JoinColumn(name=\"entity_id\", referencedColumnName=\"id\"),\n     *   @ORM\\JoinColumn(name=\"entity_type\", referencedColumnName=\"entity_type\"),\n     * })\n     */\n    protected $page;\n}",
            "<?php\nuse Doctrine\\ORM\\Mapping as ORM;\n\nfinal class DoctrineNestedJoinColumns\n{\n    #[ORM\\JoinColumn(name: 'entity_id', referencedColumnName: 'id')]\n    #[ORM\\JoinColumn(name: 'entity_type', referencedColumnName: 'entity_type')]\n    protected $page;\n}",
        );
    }

    #[test]
    fn fully_qualifies_an_inverse_join_column_that_needs_a_new_import() {
        check(
            "<?php\nuse Doctrine\\ORM\\Mapping\\JoinColumn;\nuse Doctrine\\ORM\\Mapping\\JoinTable;\n\nfinal class DoctrineJoinColumnNestedInJoinTable\n{\n    /**\n     * @JoinTable(name=\"lemma_type\",\n     *      inverseJoinColumns={@JoinColumn(name=\"lemma_id\", referencedColumnName=\"lemma_id\")}\n     * )\n     */\n    private iterable $lemmas;\n}",
            "<?php\nuse Doctrine\\ORM\\Mapping\\JoinColumn;\nuse Doctrine\\ORM\\Mapping\\JoinTable;\n\nfinal class DoctrineJoinColumnNestedInJoinTable\n{\n    #[JoinTable(name: 'lemma_type')]\n    #[\\Doctrine\\ORM\\Mapping\\InverseJoinColumn(name: 'lemma_id', referencedColumnName: 'lemma_id')]\n    private iterable $lemmas;\n}",
        );
    }

    #[test]
    fn appends_after_an_existing_attribute() {
        check(
            "<?php\nuse Doctrine\\ORM\\Mapping as ORM;\n\n/**\n * @ORM\\Table(name=\"api_alert\")\n */\n#[ApiResource]\nclass Alert\n{\n}",
            "<?php\nuse Doctrine\\ORM\\Mapping as ORM;\n\n#[ApiResource]\n#[ORM\\Table(name: 'api_alert')]\nclass Alert\n{\n}",
        );
    }

    #[test]
    fn skips_an_unconfigured_annotation() {
        unchanged("<?php\nuse Doctrine\\ORM\\Mapping as ORM;\n\n/**\n * @ORM\\Entity\n */\nclass Skipped\n{\n}");
    }

    #[test]
    fn skips_nested_annotations_of_a_tag_it_cannot_read() {
        unchanged(
            "<?php\n/**\n * @\\Doctrine\\ORM\\Mapping\\Table('user', indexes={\n *  @\\Doctrine\\ORM\\Mapping\\Index(name=\"name_index\", columns={\"name\"}),\n * })\n */\nclass SingleQuote\n{\n}\n",
        );
    }

    #[test]
    fn configure_rejects_unknown_value_object() {
        let mut rule = NestedAnnotationToAttribute::new(None);
        let result = rule.configure(r#"[{"@class": "Rector\\Php80\\ValueObject\\Unknown", "tag": "A"}]"#);
        assert!(result.is_err(), "expected an error for an unknown value object");
    }
}
