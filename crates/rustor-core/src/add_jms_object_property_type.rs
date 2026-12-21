//! Types an untyped property whose JMS Serializer `#[Type(...)]` attribute
//! names a class as `?Class = null`. The class must be known to exist; generic
//! types stay untyped. See jmspropertytype for the safety checks.

use std::sync::Arc;

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::jmspropertytype::{self, Property};

/// The JMS and PHPDoc type keywords that name no class.
const KEYWORD_TYPES: [&str; 24] = [
    "string", "int", "integer", "float", "double", "real", "bool", "boolean", "array", "iterable", "object", "mixed",
    "callable", "callback", "resource", "null", "void", "never", "true", "false", "list", "self", "static", "parent",
];

/// Types JMS-typed properties naming a class.
#[derive(Default)]
pub struct AddJmsObjectPropertyType {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
}

impl AddJmsObjectPropertyType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddJmsObjectPropertyType {
            php_version,
            class_registry: None,
        }
    }

    /// Resolves classes and ancestors against project-wide data.
    pub fn with_registry(php_version: Option<Version>, class_registry: Arc<Registry>) -> Self {
        AddJmsObjectPropertyType {
            php_version,
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for AddJmsObjectPropertyType {
    fn name(&self) -> &'static str {
        "add-jms-object-property-type"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["serializer"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        jmspropertytype::apply(
            context.arena,
            root,
            self.php_version,
            self.class_registry.as_deref(),
            &object_type,
        )
    }
}

fn object_type(property: Property<'_, '_>) -> Option<String> {
    if !is_class_name(&property.type_value) || KEYWORD_TYPES.contains(&property.type_value.to_lowercase().as_str()) {
        return None;
    }
    let class_name = property.type_value.strip_prefix('\\').unwrap_or(&property.type_value);
    if !property.imports.known_in(class_name, Some(property.registry)) {
        return None;
    }
    Some(format!("\\{class_name}"))
}

/// Whether the text is `\\?[A-Za-z_][A-Za-z0-9_]*(\\[A-Za-z_][A-Za-z0-9_]*)*`.
fn is_class_name(name: &str) -> bool {
    let name = name.strip_prefix('\\').unwrap_or(name);
    name.split('\\').all(|segment| {
        let mut characters = segment.chars();
        characters
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
            && characters.all(|character| character.is_ascii_alphanumeric() || character == '_')
    })
}

#[cfg(test)]
mod tests {
    use super::AddJmsObjectPropertyType;
    use rustor_base::testing::assert_rule;

    const UNTYPED: &str = "private $value;";

    fn class_code(attribute: &str, property: &str) -> String {
        format!(
            "<?php
namespace App\\Entity;

use App\\Price;
use JMS\\Serializer\\Annotation\\Type;

final class Product
{{
    #[{attribute}]
    {property}
}}"
        )
    }

    fn check(attribute: &str, expected: &str) {
        assert_rule(
            &AddJmsObjectPropertyType::default(),
            &class_code(attribute, UNTYPED),
            &class_code(attribute, expected),
        );
    }

    #[test]
    fn types_an_imported_class_constant() {
        check("Type(Price::class)", "private ?\\App\\Price $value = null;");
    }

    #[test]
    fn types_a_class_declared_in_the_file() {
        check("Type(Product::class)", "private ?\\App\\Entity\\Product $value = null;");
    }

    #[test]
    fn types_a_fully_qualified_class_string() {
        check(
            "Type('App\\Entity\\Product')",
            "private ?\\App\\Entity\\Product $value = null;",
        );
    }

    #[test]
    fn types_a_date_time_with_a_format() {
        check("Type(\"DateTime<'Y-m-d'>\")", "private ?\\DateTime $value = null;");
    }

    #[test]
    fn leaves_an_unknown_class_untouched() {
        check("Type('Missing')", UNTYPED);
    }

    #[test]
    fn leaves_a_generic_type_untouched() {
        check("Type('ArrayCollection<App\\Price>')", UNTYPED);
    }

    #[test]
    fn leaves_a_scalar_untouched() {
        check("Type('string')", UNTYPED);
    }
}
