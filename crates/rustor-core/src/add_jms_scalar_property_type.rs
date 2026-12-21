//! Types an untyped property whose JMS Serializer `#[Type(...)]` attribute
//! names a scalar as `?scalar = null`. A `@var string` over a `float` JMS type
//! (or the other way round) wins, since the value is most likely a float kept
//! as a string. See jmspropertytype for the safety checks.

use std::sync::Arc;

use php_parser::ast::Node;
use php_parser::version::Version;
use php_parser::visitor::leading::leading_token_mut;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::jmspropertytype::{self, Property};
use rustor_base::rule::internal::nodewalk::leading_token;

/// Types JMS-typed properties naming a scalar.
#[derive(Default)]
pub struct AddJmsScalarPropertyType {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
}

impl AddJmsScalarPropertyType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddJmsScalarPropertyType {
            php_version,
            class_registry: None,
        }
    }

    /// Resolves ancestors against project-wide data.
    pub fn with_registry(php_version: Option<Version>, class_registry: Arc<Registry>) -> Self {
        AddJmsScalarPropertyType {
            php_version,
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for AddJmsScalarPropertyType {
    fn name(&self) -> &'static str {
        "add-jms-scalar-property-type"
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
            &scalar_type,
        )
    }
}

/// The native property type a JMS or PHPDoc scalar spelling narrows to.
fn native_scalar(type_value: &str) -> Option<&'static str> {
    Some(match type_value.to_lowercase().as_str() {
        "string"
        | "non-empty-string"
        | "literal-string"
        | "numeric-string"
        | "non-falsy-string"
        | "truthy-string"
        | "lowercase-string"
        | "uppercase-string"
        | "class-string"
        | "non-empty-lowercase-string"
        | "non-empty-uppercase-string"
        | "non-empty-literal-string"
        | "decimal-int-string"
        | "non-decimal-int-string" => "string",
        "int" | "integer" | "positive-int" | "negative-int" | "non-negative-int" | "non-positive-int" => "int",
        "float" | "double" | "real" => "float",
        "bool" | "boolean" => "bool",
        "array" | "list" | "non-empty-array" => "array",
        "iterable" => "iterable",
        "object" => "object",
        _ => return None,
    })
}

fn scalar_type(property: Property<'_, '_>) -> Option<String> {
    let type_name = native_scalar(&property.type_value)?;
    let swapped = match property.type_value.as_str() {
        "float" => "string",
        "string" => "float",
        _ => return Some(type_name.to_string()),
    };

    let Some((_, comment)) = docblock::doc_comment(leading_token(property.statement)) else {
        return Some(type_name.to_string());
    };
    if docblock::count_tags(comment, "@var") != 1 || var_type(comment) != swapped {
        return Some(type_name.to_string());
    }
    docblock::remove_tags(property.arena, leading_token_mut(property.statement), |tag| {
        tag.name == "@var"
    });
    Some(swapped.to_string())
}

fn var_type(comment: &str) -> String {
    comment
        .split('\n')
        .find_map(|line| docblock::parse_tag_line(line).filter(|tag| tag.name == "@var"))
        .map(|tag| tag.r#type.to_lowercase())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use php_parser::ast::Arena;
    use php_parser::version::Version;
    use php_parser::{Config, parse};

    use super::AddJmsScalarPropertyType;
    use rustor_base::rector::{FileContext, Rule};
    use rustor_base::testing::{assert_rule, print};

    fn class_code(modifier: &str, body: &str) -> String {
        format!(
            "<?php
use JMS\\Serializer\\Annotation\\Type;

{modifier}class Product
{{
{body}
}}"
        )
    }

    fn other_attribute(attribute: &str) -> String {
        class_code("final ", &format!("    {attribute}\n    private $value;"))
    }

    fn check(source: &str, expected: &str) {
        assert_rule(&AddJmsScalarPropertyType::default(), source, expected);
    }

    #[test]
    fn types_a_string() {
        check(
            &class_code("final ", "    #[Type('string')]\n    private $value;"),
            &class_code("final ", "    #[Type('string')]\n    private ?string $value = null;"),
        );
    }

    #[test]
    fn maps_a_phpdoc_integer_spelling_to_int() {
        check(
            &class_code("final ", "    #[Type('positive-int')]\n    protected $value;"),
            &class_code(
                "final ",
                "    #[Type('positive-int')]\n    protected ?int $value = null;",
            ),
        );
    }

    #[test]
    fn types_a_private_property_of_a_non_final_class() {
        check(
            &class_code("", "    #[Type('bool')]\n    private $value;"),
            &class_code("", "    #[Type('bool')]\n    private ?bool $value = null;"),
        );
    }

    #[test]
    fn prefers_a_var_string_over_a_float_jms_type() {
        check(
            &class_code(
                "final ",
                "    /**\n     * @var string\n     */\n    #[Type('float')]\n    private $value;",
            ),
            &class_code("final ", "    #[Type('float')]\n    private ?string $value = null;"),
        );
    }

    #[test]
    fn leaves_a_public_property_of_a_non_final_class_untouched() {
        let source = class_code("", "    #[Type('string')]\n    public $value;");
        check(&source, &source);
    }

    #[test]
    fn leaves_a_generic_array_untouched() {
        let source = class_code("final ", "    #[Type('array<string>')]\n    private $value;");
        check(&source, &source);
    }

    #[test]
    fn leaves_a_class_type_untouched() {
        let source = class_code("final ", "    #[Type(\\DateTime::class)]\n    private $value;");
        check(&source, &source);
    }

    #[test]
    fn leaves_a_property_with_a_default_untouched() {
        let source = class_code("final ", "    #[Type('string')]\n    private $value = 'x';");
        check(&source, &source);
    }

    #[test]
    fn leaves_a_property_of_another_type_attribute_untouched() {
        let source = other_attribute("#[\\Other\\Type('string')]");
        check(&source, &source);
    }

    #[test]
    fn leaves_a_relation_untouched() {
        let source = class_code(
            "final ",
            "    #[Type('string')]\n    #[\\Doctrine\\ORM\\Mapping\\ManyToOne]\n    private $value;",
        );
        check(&source, &source);
    }

    #[test]
    fn leaves_a_class_using_a_trait_untouched() {
        let source = class_code("final ", "    use Named;\n\n    #[Type('string')]\n    private $value;");
        check(&source, &source);
    }

    #[test]
    fn leaves_a_property_a_parent_declares_untouched() {
        let source = "<?php
use JMS\\Serializer\\Annotation\\Type;
class Base
{
    protected $value;
}
final class Product extends Base
{
    #[Type('string')]
    protected $value;
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_class_extending_an_unscanned_parent_untouched() {
        let source = "<?php
use JMS\\Serializer\\Annotation\\Type;
final class Product extends \\Vendor\\Model
{
    #[Type('string')]
    private $value;
}";
        check(source, source);
    }

    #[test]
    fn skips_below_php_80() {
        let source = class_code("final ", "    #[Type('string')]\n    private $value;");
        let arena = Arena::new();
        let result = parse(
            &arena,
            source.as_bytes(),
            Config {
                version: Some(Version::new(8, 1)),
            },
        )
        .expect("supported version");
        let mut root = result.root.expect("root node");
        let context = FileContext::new(&arena, &mut root);
        AddJmsScalarPropertyType::new(Some(Version::new(7, 4))).apply(&mut root, &context);
        assert_eq!(print(&root), source);
    }
}
