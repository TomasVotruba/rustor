//! Renames configured properties, a port of Rector's RenamePropertyRector. A
//! fetch is renamed only when its object or class is proven the configured
//! class or a subtype; the declaration in such a class, or in one using the
//! configured trait, is renamed alongside. Like Rector, a fetch name matches
//! case-insensitively.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Identifier, Node};
use serde_json::Value;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::objecttype::{self, Resolver, Scope};
use rustor_base::rule::internal::tokens;

const RENAME_PROPERTY_CLASS: &str = "Rector\\Renaming\\ValueObject\\RenameProperty";

struct PropertyRename {
    class: String,
    old_property: String,
    new_property: String,
}

/// Renames the configured properties.
#[derive(Default)]
pub struct RenameProperty {
    class_registry: Option<Arc<Registry>>,
    renames: Vec<PropertyRename>,
}

impl RenameProperty {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        RenameProperty {
            class_registry: Some(class_registry),
            renames: Vec::new(),
        }
    }

    /// Reads RenameProperty objects.
    pub fn configure(&mut self, configuration: &str) -> Result<(), String> {
        let items: Option<Vec<Value>> =
            serde_json::from_str(configuration.trim()).map_err(|error| error.to_string())?;
        let mut renames = Vec::new();
        for item in items.unwrap_or_default() {
            let class = string_field(&item, "@class")?;
            if class != RENAME_PROPERTY_CLASS {
                return Err(format!("unsupported configuration {class:?}"));
            }
            let type_name = string_field(&item, "type")?;
            let old_property = string_field(&item, "oldProperty")?;
            let new_property = string_field(&item, "newProperty")?;
            if type_name.is_empty() || old_property.is_empty() || new_property.is_empty() {
                return Err(format!("incomplete property rename {item}"));
            }
            renames.push(PropertyRename {
                class: type_name.strip_prefix('\\').unwrap_or(type_name).to_string(),
                old_property: old_property.to_string(),
                new_property: new_property.to_string(),
            });
        }
        self.renames = renames;
        Ok(())
    }

    /// Records the rename of a property name - an identifier, or the `$name`
    /// variable of a static fetch - when the fetched types match a rename.
    fn rename_fetch(
        &self,
        resolver: &Resolver<'_, '_, '_>,
        property: Option<&Node<'_>>,
        prefix: &str,
        types: &[String],
        renamed: &mut HashMap<usize, String>,
    ) {
        let name_node = match property {
            Some(Node::ExprVariable(variable)) => variable.name.as_ref(),
            other => other,
        };
        let Some(Node::Identifier(identifier)) = name_node else {
            return;
        };
        let name = text(identifier.value);
        // Rector matches the name case-insensitively
        if let Some(rename) = self.renames.iter().find(|rename| {
            name.eq_ignore_ascii_case(&format!("{prefix}{}", rename.old_property))
                && resolver.all_subtypes(types, &rename.class)
        }) {
            renamed.insert(address(identifier), format!("{prefix}{}", rename.new_property));
        }
    }

    /// Records the rename of a property the class-like declares when it is the
    /// configured class, a subtype, or uses the configured trait, unless it
    /// already declares the new name.
    fn rename_declarations(
        &self,
        resolver: &Resolver<'_, '_, '_>,
        scope: &Scope<'_, '_>,
        renamed: &mut HashMap<usize, String>,
    ) {
        // the names as earlier renames of this class-like leave them
        let mut declared = declared_properties(scope.class_like);
        for rename in &self.renames {
            if !resolver.is_subtype(&scope.class_name, &rename.class) {
                continue;
            }
            let new_name = format!("${}", rename.new_property);
            if declared.iter().any(|(_, name)| *name == new_name) {
                continue;
            }
            let old_name = format!("${}", rename.old_property);
            if let Some(entry) = declared.iter_mut().find(|(_, name)| *name == old_name) {
                entry.1 = new_name.clone();
                renamed.insert(entry.0, new_name);
            }
        }
    }
}

/// A JSON object field, its key matched case-insensitively as Go's decoder
/// does; a missing field reads as empty.
fn string_field<'v>(item: &'v Value, name: &str) -> Result<&'v str, String> {
    let Some(object) = item.as_object() else {
        return Err("expected a list of RenameProperty objects".to_string());
    };
    match object.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)) {
        None | Some((_, Value::Null)) => Ok(""),
        Some((_, Value::String(value))) => Ok(value),
        Some(_) => Err(format!("{name} is not a string")),
    }
}

fn address(identifier: &Identifier<'_>) -> usize {
    std::ptr::from_ref(identifier) as *const () as usize
}

/// The name identifiers of the property statements a class-like declares, by
/// address; a promoted constructor parameter is not one, as in Rector.
fn declared_properties(class_like: Option<&Node<'_>>) -> Vec<(usize, String)> {
    let statements = match class_like {
        Some(Node::StmtClass(typed)) => typed.stmts.as_deref(),
        Some(Node::StmtTrait(typed)) => typed.stmts.as_deref(),
        Some(Node::StmtInterface(typed)) => typed.stmts.as_deref(),
        Some(Node::StmtEnum(typed)) => typed.stmts.as_deref(),
        _ => None,
    };
    let mut declared = Vec::new();
    for statement in statements.unwrap_or_default() {
        let Node::StmtPropertyList(property_list) = statement else {
            continue;
        };
        for property in property_list.props.iter().flatten() {
            let Node::StmtProperty(property) = property else {
                continue;
            };
            let Some(Node::ExprVariable(variable)) = property.var.as_ref() else {
                continue;
            };
            if let Some(Node::Identifier(identifier)) = variable.name.as_ref() {
                declared.push((address(identifier), text(identifier.value).to_string()));
            }
        }
    }
    declared
}

impl Rule for RenameProperty {
    fn name(&self) -> &'static str {
        "rename-property"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self.renames.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut renamed = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| match node {
                Node::ExprPropertyFetch(fetch) => {
                    if let Some(types) = fetch.var.as_ref().and_then(|var| resolver.object_types(var, scope)) {
                        self.rename_fetch(&resolver, fetch.prop.as_ref(), "", &types, &mut renamed);
                    }
                }
                Node::ExprNullsafePropertyFetch(fetch) => {
                    if let Some(types) = fetch.var.as_ref().and_then(|var| resolver.object_types(var, scope)) {
                        self.rename_fetch(&resolver, fetch.prop.as_ref(), "", &types, &mut renamed);
                    }
                }
                Node::ExprStaticPropertyFetch(fetch) => {
                    if let Some(types) = fetch
                        .class
                        .as_ref()
                        .and_then(|class| resolver.class_types(class, scope))
                    {
                        self.rename_fetch(&resolver, fetch.prop.as_ref(), "$", &types, &mut renamed);
                    }
                }
                Node::StmtClass(_) | Node::StmtTrait(_) | Node::StmtInterface(_) | Node::StmtEnum(_) => {
                    self.rename_declarations(&resolver, scope, &mut renamed);
                }
                _ => {}
            });
        }
        if renamed.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            if let Node::Identifier(identifier) = node
                && let Some(new_name) = renamed.get(&address(identifier))
            {
                if let Some(token) = identifier.identifier_tkn {
                    identifier.identifier_tkn = Some(tokens::with_value(arena, token, new_name));
                }
                identifier.value = Some(arena.alloc_str(new_name).as_bytes());
            }
            true
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::RenameProperty;
    use rustor_base::classresolver::Registry;
    use rustor_base::testing::{assert_rule, with_root};

    /// Stands in for the Source directory of Rector's fixtures, declared in
    /// another file and known through the registry.
    const SOURCES: &str = "<?php
namespace Source;
final class ClassWithProperties {}
class ParentClassWithOldProperty { public bool $oldProperty = false; }
";

    const CONFIGURATION: &str = r#"[
	{"@class": "Rector\\Renaming\\ValueObject\\RenameProperty", "type": "Source\\ClassWithProperties", "oldProperty": "oldProperty", "newProperty": "newProperty"},
	{"@class": "Rector\\Renaming\\ValueObject\\RenameProperty", "type": "Source\\ClassWithProperties", "oldProperty": "anotherOldProperty", "newProperty": "anotherNewProperty"},
	{"@class": "Rector\\Renaming\\ValueObject\\RenameProperty", "type": "Fixture\\ClassWithOldProperty", "oldProperty": "oldProperty", "newProperty": "newProperty"},
	{"@class": "Rector\\Renaming\\ValueObject\\RenameProperty", "type": "Fixture\\ClassWithOldProperty2", "oldProperty": "oldProperty", "newProperty": "newProperty"},
	{"@class": "Rector\\Renaming\\ValueObject\\RenameProperty", "type": "Fixture\\DoNotChangeToPropertyExists", "oldProperty": "oldProperty", "newProperty": "newProperty"},
	{"@class": "Rector\\Renaming\\ValueObject\\RenameProperty", "type": "Source\\ParentClassWithOldProperty", "oldProperty": "oldProperty", "newProperty": "newProperty"},
	{"@class": "Rector\\Renaming\\ValueObject\\RenameProperty", "type": "Fixture\\MyClass", "oldProperty": "_config", "newProperty": "config"},
	{"@class": "Rector\\Renaming\\ValueObject\\RenameProperty", "type": "Fixture\\InstanceConfigTrait", "oldProperty": "defaultConfig", "newProperty": "defaultConfigNew"}
]"#;

    fn assert_case(source: &str, expected: &str, configuration: &str) {
        let mut registry = Registry::new();
        with_root(SOURCES, |_, root| registry.collect(root));
        with_root(source, |_, root| registry.collect(root));
        let mut rule = RenameProperty::with_registry(Arc::new(registry));
        if !configuration.is_empty() {
            rule.configure(configuration).expect("configure");
        }
        assert_rule(&rule, source, expected);
    }

    #[test]
    fn applies() {
        let cases = [
            // renames a property in a child class and the fetch on a typed property
            (
                r#"<?php namespace Fixture; use Source\ParentClassWithOldProperty; class ChildClassWithOldProperty extends ParentClassWithOldProperty { public bool $oldProperty = true; public function run(): bool { return $this->oldProperty; } } class FromChild { public ChildClassWithOldProperty $child; public function run() { return $this->child->oldProperty; } }"#,
                r#"<?php namespace Fixture; use Source\ParentClassWithOldProperty; class ChildClassWithOldProperty extends ParentClassWithOldProperty { public bool $newProperty = true; public function run(): bool { return $this->newProperty; } } class FromChild { public ChildClassWithOldProperty $child; public function run() { return $this->child->newProperty; } }"#,
            ),
            // renames a property and its fetch in another class
            (
                "<?php namespace Fixture; class ClassWithOldProperty2 { public $oldProperty; } class OtherClass { public ClassWithOldProperty2 $classWithOldProperty; public function run() { return $this->classWithOldProperty->oldProperty; } }",
                "<?php namespace Fixture; class ClassWithOldProperty2 { public $newProperty; } class OtherClass { public ClassWithOldProperty2 $classWithOldProperty; public function run() { return $this->classWithOldProperty->newProperty; } }",
            ),
            // renames a property and its fetch on this
            (
                "<?php namespace Fixture; class ClassWithOldProperty { public $oldProperty; public function run() { return $this->oldProperty; } }",
                "<?php namespace Fixture; class ClassWithOldProperty { public $newProperty; public function run() { return $this->newProperty; } }",
            ),
            // renames only the fetch when the new property exists
            (
                "<?php namespace Fixture; class DoNotChangeToPropertyExists { public $oldProperty; public $newProperty; public function run() { return $this->oldProperty; } }",
                "<?php namespace Fixture; class DoNotChangeToPropertyExists { public $oldProperty; public $newProperty; public function run() { return $this->newProperty; } }",
            ),
            // renames fetches on a new instance in top-level code
            (
                r#"<?php namespace Fixture; use Source\ClassWithProperties; $someService = new ClassWithProperties(); $someService->oldProperty = 5; $someService->anotherOldProperty = 5;"#,
                r#"<?php namespace Fixture; use Source\ClassWithProperties; $someService = new ClassWithProperties(); $someService->newProperty = 5; $someService->anotherNewProperty = 5;"#,
            ),
            // renames a trait property fetch and the declaration in the class using it
            (
                "<?php namespace Fixture; trait InstanceConfigTrait { protected array $config = []; public function initCfg(): void { $this->config = $this->defaultConfig; } } final class UseTraitInClass { use InstanceConfigTrait; protected array $defaultConfig = []; }",
                "<?php namespace Fixture; trait InstanceConfigTrait { protected array $config = []; public function initCfg(): void { $this->config = $this->defaultConfigNew; } } final class UseTraitInClass { use InstanceConfigTrait; protected array $defaultConfigNew = []; }",
            ),
            // renames a static property and its self and static fetches
            (
                "<?php namespace Fixture; class MyClass { protected static array $_config = ['tmp']; public static function test() { $tmp = self::$_config; return static::$_config; } }",
                "<?php namespace Fixture; class MyClass { protected static array $config = ['tmp']; public static function test() { $tmp = self::$config; return static::$config; } }",
            ),
            // renames a nullsafe fetch on a typed parameter
            (
                r#"<?php namespace Fixture; use Source\ClassWithProperties; function run(?ClassWithProperties $service) { return $service?->oldProperty; }"#,
                r#"<?php namespace Fixture; use Source\ClassWithProperties; function run(?ClassWithProperties $service) { return $service?->newProperty; }"#,
            ),
            // skips a class not configured
            (
                "<?php namespace Fixture; class SkipNotConfiguredClass { public $oldProperty; public function run() { return $this->oldProperty; } }",
                "<?php namespace Fixture; class SkipNotConfiguredClass { public $oldProperty; public function run() { return $this->oldProperty; } }",
            ),
            // renames a fetch written in another case, as Rector does
            (
                r#"<?php namespace Fixture; use Source\ClassWithProperties; $someService = new ClassWithProperties(); $someService->anotherOLDProperty = 5;"#,
                r#"<?php namespace Fixture; use Source\ClassWithProperties; $someService = new ClassWithProperties(); $someService->anotherNewProperty = 5;"#,
            ),
            // skips a fetch on an unknown object
            (
                "<?php namespace Fixture; function run($service) { return $service->oldProperty; }",
                "<?php namespace Fixture; function run($service) { return $service->oldProperty; }",
            ),
            // skips top-level code when a global is reachable
            (
                r#"<?php namespace Fixture; use Source\ClassWithProperties; $someService = new ClassWithProperties(); function change() { global $someService; } $someService->oldProperty = 5;"#,
                r#"<?php namespace Fixture; use Source\ClassWithProperties; $someService = new ClassWithProperties(); function change() { global $someService; } $someService->oldProperty = 5;"#,
            ),
        ];
        for (source, expected) in cases {
            assert_case(source, expected, CONFIGURATION);
        }
    }

    #[test]
    fn applies_without_configuration() {
        let source = "<?php namespace Fixture; class ClassWithOldProperty { public $oldProperty; public function run() { return $this->oldProperty; } }";
        assert_case(source, source, "");
    }

    #[test]
    fn configure_rejects_unknown_value_object() {
        let result = RenameProperty::new().configure(
            r#"[{"@class": "Rector\\Renaming\\ValueObject\\Unknown", "type": "A", "oldProperty": "a", "newProperty": "b"}]"#,
        );
        assert!(result.is_err());
    }
}
