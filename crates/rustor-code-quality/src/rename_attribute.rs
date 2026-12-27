//! Renames configured attribute classes on a class, a method, a property or a
//! parameter, writing the new name fully qualified.

use std::collections::HashMap;

use php_parser::ast::{Arena, Node, Vec};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;
use serde_json::Value;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrineannotation;
use rustor_base::rule::internal::nodeutil::fully_qualified_name;
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token};

/// Renames attributes per its configuration; unconfigured it changes nothing.
#[derive(Default)]
pub struct RenameAttribute {
    php_version: Option<Version>,
    /// Keyed by the lowercased old attribute class.
    new_by_old: HashMap<String, String>,
}

impl RenameAttribute {
    pub fn new(php_version: Option<Version>) -> Self {
        RenameAttribute {
            php_version,
            new_by_old: HashMap::new(),
        }
    }

    /// Reads a list of RenameAttribute value objects.
    pub fn configure(&mut self, configuration: &str) -> Result<(), String> {
        let renames: Option<std::vec::Vec<Value>> = serde_json::from_str(configuration.trim())
            .map_err(|error| format!("expected a list of RenameAttribute objects: {error}"))?;
        let mut new_by_old = HashMap::new();
        for rename in renames.unwrap_or_default() {
            let old_attribute = string_field(&rename, "oldAttribute")?;
            let new_attribute = string_field(&rename, "newAttribute")?;
            let old_attribute = old_attribute.strip_prefix('\\').unwrap_or(old_attribute);
            let new_attribute = new_attribute.strip_prefix('\\').unwrap_or(new_attribute);
            if old_attribute.is_empty() || new_attribute.is_empty() {
                return Err("RenameAttribute needs both oldAttribute and newAttribute".to_string());
            }
            // the first rename of an attribute wins, as in Rector
            new_by_old
                .entry(old_attribute.to_lowercase())
                .or_insert_with(|| new_attribute.to_string());
        }
        self.new_by_old = new_by_old;
        Ok(())
    }

    fn rename_in<'a>(&self, arena: &'a Arena, attr_groups: Option<&mut Vec<'a, Node<'a>>>) -> bool {
        let mut changed = false;
        for group in attr_groups.into_iter().flatten() {
            let Node::AttributeGroup(group) = group else {
                continue;
            };
            for attribute in group.attrs.iter_mut().flatten() {
                let Node::Attribute(attribute) = attribute else {
                    continue;
                };
                let Some(name) = attribute.name.as_ref() else {
                    continue;
                };
                // a short name another rule added, e.g. AnnotationToAttributeRector, has no namespaced name in Rector
                if name.attributes().get(doctrineannotation::ADDED_SHORT_NAME).is_some() {
                    continue;
                }
                let Some(resolved) = resolved_name(name) else {
                    continue;
                };
                let Some(new_attribute) = self.new_by_old.get(&resolved.to_lowercase()) else {
                    continue;
                };
                let trivia = leading_token(name).and_then(|token| token.free_floating);
                attribute.name = Some(fully_qualified_name(arena, new_attribute, trivia));
                changed = true;
            }
        }
        changed
    }
}

/// A string field of a JSON object, its key matched case-insensitively as Go's
/// decoder does; a missing field reads as empty.
fn string_field<'v>(item: &'v Value, name: &str) -> Result<&'v str, String> {
    let Some(object) = item.as_object() else {
        return Err("expected a list of RenameAttribute objects".to_string());
    };
    match object.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)) {
        None | Some((_, Value::Null)) => Ok(""),
        Some((_, Value::String(value))) => Ok(value),
        Some(_) => Err(format!(
            "expected a list of RenameAttribute objects: {name} is not a string"
        )),
    }
}

impl Rule for RenameAttribute {
    fn name(&self) -> &'static str {
        "rename-attribute"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self.new_by_old.is_empty()
            || self
                .php_version
                .is_some_and(|version| version.less(&Version::new(8, 0)))
        {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            changed |= match node {
                Node::StmtClass(owner) => self.rename_in(arena, owner.attr_groups.as_mut()),
                Node::StmtClassMethod(owner) => self.rename_in(arena, owner.attr_groups.as_mut()),
                Node::StmtPropertyList(owner) => self.rename_in(arena, owner.attr_groups.as_mut()),
                Node::Parameter(owner) => self.rename_in(arena, owner.attr_groups.as_mut()),
                _ => false,
            };
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::RenameAttribute;
    use rustor_base::testing::assert_rule;

    const CONFIGURATION: &str = r#"[
	{"@class": "Rector\\Renaming\\ValueObject\\RenameAttribute", "oldAttribute": "Source\\SimpleRoute", "newAttribute": "Source\\NextRoute"},
	{"@class": "Rector\\Renaming\\ValueObject\\RenameAttribute", "oldAttribute": "\\Source\\SimpleParamAttribute", "newAttribute": "Source\\NextParamAttribute"}
]"#;

    fn configured(php_version: Option<Version>) -> RenameAttribute {
        let mut rule = RenameAttribute::new(php_version);
        rule.configure(CONFIGURATION).expect("configure");
        rule
    }

    #[test]
    fn applies() {
        let cases = [
            // renames an imported attribute on a method
            (
                "<?php\nnamespace App;\nuse Source\\SimpleRoute;\nfinal class SomeClass\n{\n    #[SimpleRoute()]\n    public function subscribe() {}\n}\n",
                "<?php\nnamespace App;\nuse Source\\SimpleRoute;\nfinal class SomeClass\n{\n    #[\\Source\\NextRoute()]\n    public function subscribe() {}\n}\n",
            ),
            // renames every occurrence, arguments kept
            (
                "<?php\nuse Source\\SimpleRoute;\nclass SomeClass\n{\n    #[SimpleRoute()]\n    #[simpleroute('another')]\n    public function subscribe() {}\n}\n",
                "<?php\nuse Source\\SimpleRoute;\nclass SomeClass\n{\n    #[\\Source\\NextRoute()]\n    #[\\Source\\NextRoute('another')]\n    public function subscribe() {}\n}\n",
            ),
            // renames an attribute on a promoted parameter
            (
                "<?php\nuse Source\\SimpleParamAttribute;\nfinal class OnParam\n{\n    public function __construct(\n        #[SimpleParamAttribute]\n        private ServiceA $serviceA,\n    ) {}\n}\n",
                "<?php\nuse Source\\SimpleParamAttribute;\nfinal class OnParam\n{\n    public function __construct(\n        #[\\Source\\NextParamAttribute]\n        private ServiceA $serviceA,\n    ) {}\n}\n",
            ),
            // renames attributes on a class and a property
            (
                "<?php\n#[\\Source\\SimpleRoute]\nclass SomeClass\n{\n    #[Source\\SimpleRoute] public $property;\n}\n",
                "<?php\n#[\\Source\\NextRoute]\nclass SomeClass\n{\n    #[\\Source\\NextRoute] public $property;\n}\n",
            ),
            // skips a same-named attribute from another namespace
            (
                "<?php\nnamespace App;\nclass SomeClass\n{\n    #[SimpleRoute]\n    public function run() {}\n}\n",
                "<?php\nnamespace App;\nclass SomeClass\n{\n    #[SimpleRoute]\n    public function run() {}\n}\n",
            ),
            // skips an attribute on a function, which Rector does not visit
            (
                "<?php\n#[\\Source\\SimpleRoute]\nfunction run() {}\n",
                "<?php\n#[\\Source\\SimpleRoute]\nfunction run() {}\n",
            ),
        ];
        for (source, expected) in cases {
            assert_rule(&configured(None), source, expected);
        }
    }

    #[test]
    fn changes_nothing_unconfigured() {
        let source = "<?php\n#[\\Source\\SimpleRoute]\nclass SomeClass {}\n";
        assert_rule(&RenameAttribute::new(None), source, source);
    }

    #[test]
    fn skips_before_php80() {
        let source = "<?php\n#[\\Source\\SimpleRoute]\nclass SomeClass {}\n";
        assert_rule(&configured(Some(Version::new(7, 4))), source, source);
    }

    #[test]
    fn configure_rejects_malformed() {
        assert!(RenameAttribute::new(None).configure(r#"{"Old": "New"}"#).is_err());
    }
}
