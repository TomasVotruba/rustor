//! Reads a property of an interface through the classes its `@phpstan-require-extends` tags name.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Node, StmtTrait};

use super::{Class, Collector, Type, normalize, record_properties};
use crate::rule::internal::docclass::Imports;
use crate::rule::internal::nativeclass;

const TAGS: [&str; 2] = ["@phpstan-require-extends", "@psalm-require-extends"];

/// The lowercased classes the require-extends tags of a docblock name; empty for a tag naming anything else.
pub(super) fn required_classes(doc: &str, imports: &Imports) -> Vec<String> {
    let mut classes = Vec::new();
    for tag in TAGS {
        let mut rest = doc;
        while let Some(index) = rest.find(tag) {
            rest = &rest[index + tag.len()..];
            if !rest.starts_with([' ', '\t']) {
                continue;
            }
            let name = rest.trim_start_matches([' ', '\t']);
            let name = &name[..name.find(|c: char| c.is_whitespace() || c == '*').unwrap_or(name.len())];
            classes.push(imports.resolve(name).map(|name| normalize(&name)).unwrap_or_default());
        }
    }
    classes
}

impl Collector {
    /// Records the declared type of each property a trait declares.
    pub(super) fn record_trait_property_types(&mut self, trait_key: String, node: &StmtTrait<'_>) {
        if let Some(existing) = self.trait_property_types.get_mut(&trait_key) {
            *existing = None;
            return;
        }
        let mut declared = Class::default();
        let mut complete = true;
        for statement in node.stmts.iter().flatten() {
            match statement {
                Node::StmtTraitUse(_) => complete = false,
                Node::StmtPropertyList(list) => {
                    complete &= list.hooks.is_none();
                    record_properties(&mut declared, list);
                }
                _ => {}
            }
        }
        self.trait_property_types
            .insert(trait_key, complete.then_some(declared.properties));
    }

    /// The native type PHPStan reads for a non-static property of an interface on PHP 8.2 and later: the type of
    /// the property the classes its require-extends tags name declare. None unless every interface on the way is
    /// known, declares no property and no magic accessor, the interface itself names no required class (that
    /// class may allow dynamic properties), and every required class declares the property with the same type.
    pub fn interface_property_type(&self, interface_fqn: &str, property_name: &str) -> Option<&Type> {
        let root = normalize(interface_fqn);
        if !self.class(&root)?.require_extends.is_empty() {
            return None;
        }
        let mut queue = vec![root];
        let mut seen = HashSet::new();
        let mut required = Vec::new();
        while let Some(name) = queue.pop() {
            if !seen.insert(name.clone()) {
                continue;
            }
            let Some(current) = self.class(&name) else {
                // PHP's own interfaces declare no magic accessor and require no class
                if nativeclass::exists(&name) {
                    continue;
                }
                return None;
            };
            if current.ambiguous
                || !current.is_interface
                || !current.properties.is_empty()
                || !current.hooked_properties.is_empty()
                || ["__get", "__set", "__isset"]
                    .iter()
                    .any(|magic| current.methods.contains_key(*magic))
            {
                return None;
            }
            required.extend(current.require_extends.iter().cloned());
            queue.extend(current.interfaces.iter().cloned());
        }
        let mut found: Option<&Type> = None;
        for class in &required {
            let declared = self.native_property_type(class, property_name)?;
            if found.is_some_and(|first| first.source != declared.source) {
                return None;
            }
            found = Some(declared);
        }
        found
    }

    /// The declared type of a non-static property a class, its traits or its parents declare. None when a class
    /// or trait on the way is unknown, or the property is static, has hooks or no type.
    fn native_property_type(&self, class_fqn: &str, property_name: &str) -> Option<&Type> {
        let static_key = format!("::{property_name}");
        let mut seen = HashSet::new();
        let mut name = normalize(class_fqn);
        while !name.is_empty() && seen.insert(name.clone()) {
            let current = self.class(&name)?;
            if current.ambiguous
                || current.is_interface
                || current.properties.contains_key(&static_key)
                || current.hooked_properties.contains_key(property_name)
            {
                return None;
            }
            let mut found = current.properties.get(property_name);
            for trait_name in &current.traits {
                let properties: &HashMap<String, Type> = self.trait_property_types.get(trait_name)?.as_ref()?;
                if properties.contains_key(&static_key) {
                    return None;
                }
                if let Some(declared) = properties.get(property_name) {
                    if found.is_some_and(|first| first.source != declared.source) {
                        return None;
                    }
                    found = found.or(Some(declared));
                }
            }
            if let Some(declared) = found {
                return (!declared.source.is_empty()).then_some(declared);
            }
            name = current.parent.clone();
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::Collector;
    use crate::testing::with_root;

    fn collect(source: &str) -> Collector {
        with_root(source, |_, root| {
            let mut collector = Collector::new();
            collector.collect(root);
            collector
        })
    }

    #[test]
    fn interface_property_type() {
        let collector = collect(
            "<?php
namespace App;
trait SavableTrait { public int|string|null $id = null; }
trait OtherTrait { public ?string $handle = null; }
class Savable { use SavableTrait; }
class Field extends Savable { use OtherTrait; public $untyped; }
/** @phpstan-require-extends Field */
interface FieldInterface extends \\Countable {}
interface ContainerInterface extends FieldInterface {}
interface Magic extends FieldInterface { public function __get($name); }
interface Unknown extends FieldInterface, Missing {}",
        );
        let id = collector.interface_property_type("App\\ContainerInterface", "id");
        assert_eq!(id.map(|declared| declared.source.as_str()), Some("int|string|null"));
        let handle = collector.interface_property_type("App\\ContainerInterface", "handle");
        assert_eq!(handle.map(|declared| declared.source.as_str()), Some("?string"));
        assert!(
            collector
                .interface_property_type("App\\ContainerInterface", "untyped")
                .is_none()
        );
        assert!(
            collector
                .interface_property_type("App\\ContainerInterface", "missing")
                .is_none()
        );
        assert!(
            collector.interface_property_type("App\\FieldInterface", "id").is_none(),
            "the interface naming the class itself"
        );
        assert!(collector.interface_property_type("App\\Magic", "id").is_none());
        assert!(collector.interface_property_type("App\\Unknown", "id").is_none());
    }
}
