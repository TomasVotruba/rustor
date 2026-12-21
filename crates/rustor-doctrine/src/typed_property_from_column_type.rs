//! Types an untyped property from its Doctrine column mapping, a port of Rector's TypedPropertyFromColumnTypeRector:
//! `@ORM\Column(type="string")` or `#[ORM\Column(type: 'string')]` becomes `?string $name = null`, or `string` when
//! the column says `nullable=false`. Requires PHP 7.4+.
//!
//! Beyond Rector it leaves alone a property a subclass, an ancestor or a trait may redeclare.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docclass;
use rustor_base::rule::internal::doctrine::{
    add_property_type, column_type, is_nullable_column, node_address, typeable_properties,
};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, token_text};
use rustor_base::rule::internal::snippet::{parse_expression, replacement};

/// Maps a Doctrine column type to the PHP type it hydrates to.
const COLUMN_TYPES: [(&str, &str); 27] = [
    ("tinyint", "bool"),
    ("boolean", "bool"),
    ("smallint", "int"),
    ("mediumint", "int"),
    ("int", "int"),
    ("integer", "int"),
    ("numeric", "int"),
    ("float", "float"),
    ("double", "float"),
    ("real", "float"),
    ("decimal", "string"),
    ("bigint", "string"),
    ("tinytext", "string"),
    ("mediumtext", "string"),
    ("longtext", "string"),
    ("text", "string"),
    ("varchar", "string"),
    ("string", "string"),
    ("char", "string"),
    ("binary", "string"),
    ("varbinary", "string"),
    ("set", "string"),
    ("date", "\\DateTimeInterface"),
    ("datetime", "\\DateTimeInterface"),
    ("timestamp", "\\DateTimeInterface"),
    ("time", "\\DateTimeInterface"),
    ("year", "\\DateTimeInterface"),
];

/// What one property gets: its type, whether it defaults to null, and the string literal its numeric default
/// turns into.
struct Typed {
    type_text: String,
    nullable: bool,
    string_default: Option<String>,
}

/// Types the properties from their column mapping.
#[derive(Default)]
pub struct TypedPropertyFromColumnType {
    php_version: Option<Version>,
    registry: Option<Arc<Registry>>,
}

impl TypedPropertyFromColumnType {
    /// Sees the class hierarchy declared in other files.
    pub fn with_registry(php_version: Option<Version>, registry: Option<Arc<Registry>>) -> Self {
        TypedPropertyFromColumnType { php_version, registry }
    }
}

impl Rule for TypedPropertyFromColumnType {
    fn name(&self) -> &'static str {
        "doctrine-typed-property-from-column-type"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["column"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 4)))
        {
            return false;
        }
        let arena = context.arena;
        let mut typed: HashMap<usize, Typed> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let file_registry;
            let registry = match self.registry.as_deref() {
                Some(registry) => registry,
                None => {
                    let mut collected = Registry::new();
                    collected.collect(tree);
                    file_registry = collected;
                    &file_registry
                }
            };
            let imports = docclass::collect(tree);
            inspect(tree, &mut |node| {
                let Node::StmtClass(class) = node else {
                    return true;
                };
                for property in typeable_properties(class, registry) {
                    let Some(column) = column_type(property.list_node, &imports) else {
                        continue;
                    };
                    let Some((_, php_type)) = COLUMN_TYPES.iter().find(|(name, _)| *name == column) else {
                        continue;
                    };
                    let nullable = is_nullable_column(property.list_node, &imports) || property.has_null_default();
                    let string_default = if *php_type == "string" {
                        property.property.expr.as_ref().and_then(numeric_string)
                    } else {
                        None
                    };
                    let type_text = if nullable {
                        format!("?{php_type}")
                    } else {
                        php_type.to_string()
                    };
                    typed.insert(
                        node_address(property.list_node),
                        Typed {
                            type_text,
                            nullable,
                            string_default,
                        },
                    );
                }
                true
            });
        }
        if typed.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            let address = node_address(node);
            let Node::StmtPropertyList(list) = node else {
                return true;
            };
            let Some(typed) = typed.remove(&address) else {
                return true;
            };
            if let Some(text) = typed.string_default
                && let Some(Node::StmtProperty(property)) = list.props.as_mut().and_then(|props| props.first_mut())
                && let Some(value) = property.expr.take()
            {
                property.expr = Some(match parse_expression(arena, &format!("'{text}'")) {
                    Some(literal) => replacement(arena, literal, &value),
                    None => value,
                });
            }
            add_property_type(arena, list, &typed.type_text, typed.nullable);
            true
        });
        true
    }
}

/// The decimal text of a numeric default, which a string-typed column turns into a string as Rector does.
fn numeric_string(value: &Node<'_>) -> Option<String> {
    let text = token_text(value);
    match value {
        Node::ScalarLnumber(_) => parse_int(&text).map(|number| number.to_string()),
        Node::ScalarDnumber(_) => text
            .replace('_', "")
            .parse::<f64>()
            .ok()
            .map(|number| number.to_string()),
        _ => None,
    }
}

/// Parses an integer literal the way Go's `strconv.ParseInt(text, 0, 64)` does: a `0x`, `0b`, `0o` or `0` prefix
/// picks the base, underscores separate digits.
fn parse_int(text: &str) -> Option<i64> {
    let lowered = text.to_ascii_lowercase();
    let (digits, radix) = if let Some(rest) = lowered.strip_prefix("0x") {
        (rest, 16)
    } else if let Some(rest) = lowered.strip_prefix("0b") {
        (rest, 2)
    } else if let Some(rest) = lowered.strip_prefix("0o") {
        (rest, 8)
    } else if lowered.len() > 1
        && let Some(rest) = lowered.strip_prefix('0')
    {
        (rest, 8)
    } else {
        (lowered.as_str(), 10)
    };
    let digits = digits.strip_prefix('_').unwrap_or(digits);
    if digits.is_empty() || digits.starts_with('_') || digits.ends_with('_') || digits.contains("__") {
        return None;
    }
    i64::from_str_radix(&digits.replace('_', ""), radix).ok()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::TypedPropertyFromColumnType;
    use rustor_base::classresolver::Registry;
    use rustor_base::testing::{assert_rule, with_root};

    fn assert_applies(source: &str, expected: &str) {
        let mut registry = Registry::new();
        with_root(source, |_, root| registry.collect(root));
        assert_rule(
            &TypedPropertyFromColumnType::with_registry(None, Some(Arc::new(registry))),
            source,
            expected,
        );
    }

    #[test]
    fn types_nullable_columns_with_a_null_default() {
        assert_applies(
            r#"<?php
use Doctrine\ORM\Mapping as ORM;

class SimpleColumn
{
    /**
     * @ORM\Column(type="string")
     */
    private $name;

    #[ORM\Column(type: 'boolean', nullable: true)]
    private $active;

    /**
     * @ORM\Column(type="datetime", nullable=false)
     */
    private $historyDate = null;
}"#,
            r#"<?php
use Doctrine\ORM\Mapping as ORM;

class SimpleColumn
{
    /**
     * @ORM\Column(type="string")
     */
    private ?string $name = null;

    #[ORM\Column(type: 'boolean', nullable: true)]
    private ?bool $active = null;

    /**
     * @ORM\Column(type="datetime", nullable=false)
     */
    private ?\DateTimeInterface $historyDate = null;
}"#,
        );
    }

    #[test]
    fn types_a_non_nullable_column_with_a_default_as_a_string_for_decimal() {
        assert_applies(
            r#"<?php
use Doctrine\ORM\Mapping as ORM;

class DecimalDefaultValue
{
    /**
     * @ORM\Column(type="decimal", precision=10, scale=2, nullable=false)
     */
    private $total = 0;
}"#,
            r#"<?php
use Doctrine\ORM\Mapping as ORM;

class DecimalDefaultValue
{
    /**
     * @ORM\Column(type="decimal", precision=10, scale=2, nullable=false)
     */
    private string $total = '0';
}"#,
        );
    }

    #[test]
    fn types_a_non_nullable_column_the_constructor_assigns() {
        assert_applies(
            r#"<?php
use Doctrine\ORM\Mapping as ORM;

class Assigned
{
    #[ORM\Column(type: 'string', nullable: false)]
    private $surname;

    public function __construct(string $surname)
    {
        $this->surname = $surname;
    }
}"#,
            r#"<?php
use Doctrine\ORM\Mapping as ORM;

class Assigned
{
    #[ORM\Column(type: 'string', nullable: false)]
    private string $surname;

    public function __construct(string $surname)
    {
        $this->surname = $surname;
    }
}"#,
        );
    }

    #[test]
    fn types_a_non_nullable_column_leaves_a_blob_and_a_protected_property_of_an_extended_class_untouched() {
        assert_applies(
            r#"<?php
use Doctrine\ORM\Mapping as ORM;

class ColumnNotNullable
{
    /**
     * @ORM\Column(type="string", nullable=false)
     */
    private $surname;

    /**
     * @ORM\Column(type="blob")
     */
    private $content = null;

    /**
     * @ORM\Column(type="string")
     */
    protected $scopes;
}

class Child extends ColumnNotNullable
{
}"#,
            r#"<?php
use Doctrine\ORM\Mapping as ORM;

class ColumnNotNullable
{
    /**
     * @ORM\Column(type="string", nullable=false)
     */
    private string $surname;

    /**
     * @ORM\Column(type="blob")
     */
    private $content = null;

    /**
     * @ORM\Column(type="string")
     */
    protected $scopes;
}

class Child extends ColumnNotNullable
{
}"#,
        );
    }
}
