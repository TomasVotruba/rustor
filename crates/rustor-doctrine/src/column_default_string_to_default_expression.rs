//! Replaces a 'CURRENT_TIMESTAMP', 'CURRENT_TIME' or 'CURRENT_DATE' column default string with the DBAL 4.4 default
//! expression object doctrine/orm 3.6 expects.

use php_parser::ast::{Arena, Attribute, Node};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::{COLUMN_CLASS, is_attribute, named_argument};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::phpstring::decode;
use rustor_base::rule::internal::snippet::{parse_expression, replacement};

const TYPES_CLASS: &str = "Doctrine\\DBAL\\Types\\Types";

/// Each default string with its expression class and the column types it fits.
const DEFAULT_EXPRESSIONS: [(&str, &str, &[&str]); 3] = [
    (
        "CURRENT_TIMESTAMP",
        "Doctrine\\DBAL\\Schema\\DefaultExpression\\CurrentTimestamp",
        &["datetime", "datetime_immutable", "datetimetz", "datetimetz_immutable"],
    ),
    (
        "CURRENT_TIME",
        "Doctrine\\DBAL\\Schema\\DefaultExpression\\CurrentTime",
        &["time", "time_immutable"],
    ),
    (
        "CURRENT_DATE",
        "Doctrine\\DBAL\\Schema\\DefaultExpression\\CurrentDate",
        &["date", "date_immutable"],
    ),
];

/// The temporal Types constants and the column type each spells; any other constant resolves to a type no default
/// expression fits.
const TYPES_CONSTANTS: [(&str, &str); 8] = [
    ("DATE_MUTABLE", "date"),
    ("DATE_IMMUTABLE", "date_immutable"),
    ("DATETIME_MUTABLE", "datetime"),
    ("DATETIME_IMMUTABLE", "datetime_immutable"),
    ("DATETIMETZ_MUTABLE", "datetimetz"),
    ("DATETIMETZ_IMMUTABLE", "datetimetz_immutable"),
    ("TIME_MUTABLE", "time"),
    ("TIME_IMMUTABLE", "time_immutable"),
];

/// The column types Doctrine infers from a property type.
const TYPED_FIELD_TYPES: [(&str, &str); 2] = [("datetime", "datetime"), ("datetimeimmutable", "datetime_immutable")];

/// Turns `#[Column(type: 'datetime', options: ['default' => 'CURRENT_TIMESTAMP'])]` on a property or parameter into
/// `options: ['default' => new \Doctrine\DBAL\Schema\DefaultExpression\CurrentTimestamp()]`, when the column type -
/// the type argument, or else a DateTime/DateTimeImmutable property type - matches the expression.
pub struct ColumnDefaultStringToDefaultExpression;

impl Rule for ColumnDefaultStringToDefaultExpression {
    fn name(&self) -> &'static str {
        "doctrine-column-default-string-to-default-expression"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let (groups, type_node) = match node {
                Node::StmtPropertyList(typed) => {
                    let typed = &mut **typed;
                    (typed.attr_groups.as_mut(), typed.r#type.as_ref())
                }
                Node::Parameter(typed) => {
                    let typed = &mut **typed;
                    (typed.attr_groups.as_mut(), typed.r#type.as_ref())
                }
                _ => return true,
            };
            for group in groups.into_iter().flatten() {
                let Node::AttributeGroup(group) = group else {
                    continue;
                };
                for attribute in group.attrs.iter_mut().flatten() {
                    if let Node::Attribute(attribute) = attribute
                        && is_attribute(attribute, &[COLUMN_CLASS])
                    {
                        changed |= refactor_column(arena, attribute, type_node);
                    }
                }
            }
            true
        });
        changed
    }
}

/// Replaces the default string with its expression, returning whether it did.
fn refactor_column<'a>(arena: &'a Arena, attribute: &mut Attribute<'a>, type_node: Option<&Node<'_>>) -> bool {
    let Some((index, class)) = default_expression(attribute, type_node) else {
        return false;
    };
    let Some(Node::Argument(options)) = attribute.args.iter_mut().flatten().find(|argument| {
        matches!(argument, Node::Argument(argument) if identifier_name(argument.name.as_ref()) == Some("options"))
    }) else {
        return false;
    };
    let Some(Node::ExprArray(array)) = options.expr.as_mut() else {
        return false;
    };
    let Some(Node::ExprArrayItem(item)) = array.items.as_mut().and_then(|items| items.get_mut(index)) else {
        return false;
    };
    let (Some(value), Some(expression)) = (item.val.as_mut(), parse_expression(arena, &format!("new \\{class}()")))
    else {
        return false;
    };
    let replaced = replacement(arena, expression, value);
    *value = replaced;
    true
}

/// The index of the `'default' => '...'` options item to replace, with the expression class it becomes.
fn default_expression(attribute: &Attribute<'_>, type_node: Option<&Node<'_>>) -> Option<(usize, &'static str)> {
    let options = named_argument(Some(attribute), "options")?;
    let Some(Node::ExprArray(array)) = options.expr.as_ref() else {
        return None;
    };
    for (index, item) in array.items.iter().flatten().enumerate() {
        let Node::ExprArrayItem(item) = item else {
            continue;
        };
        let Some(item_value) = item.val.as_ref() else {
            continue;
        };
        if item.key.as_ref().and_then(string_value).as_deref() != Some("default") {
            continue;
        }
        let value = string_value(item_value)?;
        let (_, class, column_types) = DEFAULT_EXPRESSIONS.iter().find(|(name, _, _)| *name == value)?;
        let column_type = resolve_column_type(attribute, type_node)?;
        if !column_types.contains(&column_type.as_str()) {
            return None;
        }
        return Some((index, class));
    }
    None
}

/// The column type: the type argument, named or second positional, or else the type Doctrine infers from the
/// declared type.
fn resolve_column_type(attribute: &Attribute<'_>, type_node: Option<&Node<'_>>) -> Option<String> {
    if let Some(type_argument) = named_argument(Some(attribute), "type") {
        return type_value(type_argument.expr.as_ref()?);
    }
    if let Some(Node::Argument(argument)) = attribute.args.as_deref().unwrap_or_default().get(1)
        && argument.name.is_none()
    {
        return type_value(argument.expr.as_ref()?);
    }
    let type_node = match type_node? {
        Node::Nullable(nullable) => nullable.expr.as_ref()?,
        type_node => type_node,
    };
    if !matches!(
        type_node,
        Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_)
    ) {
        return None;
    }
    let name = resolved_name(type_node)
        .unwrap_or_default()
        .trim_start_matches('\\')
        .to_lowercase();
    TYPED_FIELD_TYPES
        .iter()
        .find(|(type_name, _)| *type_name == name)
        .map(|(_, column_type)| column_type.to_string())
}

/// A type string, or a temporal Types constant.
fn type_value(expr: &Node<'_>) -> Option<String> {
    if let Some(text) = string_value(expr) {
        return Some(text);
    }
    let Node::ExprClassConstFetch(fetch) = expr else {
        return None;
    };
    if !fetch
        .class
        .as_ref()
        .and_then(resolved_name)
        .unwrap_or_default()
        .trim_start_matches('\\')
        .eq_ignore_ascii_case(TYPES_CLASS)
    {
        return None;
    }
    let constant = identifier_name(fetch.r#const.as_ref())?;
    TYPES_CONSTANTS
        .iter()
        .find(|(name, _)| *name == constant)
        .map(|(_, column_type)| column_type.to_string())
}

fn string_value(expr: &Node<'_>) -> Option<String> {
    let Node::ScalarString(literal) = expr else {
        return None;
    };
    decode(literal.value.unwrap_or_default()).map(|(value, _)| String::from_utf8_lossy(&value).into_owned())
}

#[cfg(test)]
mod tests {
    use super::ColumnDefaultStringToDefaultExpression;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&ColumnDefaultStringToDefaultExpression, source, expected);
    }

    #[test]
    fn replaces_temporal_defaults_matching_the_column_type() {
        check(
            r#"<?php
use Doctrine\DBAL\Types\Types;
use Doctrine\ORM\Mapping as ORM;

class Entity
{
    #[ORM\Column(type: 'datetime', options: ['default' => 'CURRENT_TIMESTAMP'])]
    private $createdAt;

    #[ORM\Column(type: Types::TIME_MUTABLE, options: ['default' => 'CURRENT_TIME'])]
    private $time;

    #[ORM\Column(options: ['default' => 'CURRENT_DATE'], type: 'date')]
    private $date;

    #[ORM\Column(options: ['default' => 'CURRENT_TIMESTAMP'])]
    private ?\DateTimeImmutable $inferred = null;

    public function __construct(
        #[ORM\Column(type: 'datetime_immutable', options: ['default' => 'CURRENT_TIMESTAMP'])]
        private \DateTimeImmutable $promoted,
    ) {
    }
}"#,
            r#"<?php
use Doctrine\DBAL\Types\Types;
use Doctrine\ORM\Mapping as ORM;

class Entity
{
    #[ORM\Column(type: 'datetime', options: ['default' => new \Doctrine\DBAL\Schema\DefaultExpression\CurrentTimestamp()])]
    private $createdAt;

    #[ORM\Column(type: Types::TIME_MUTABLE, options: ['default' => new \Doctrine\DBAL\Schema\DefaultExpression\CurrentTime()])]
    private $time;

    #[ORM\Column(options: ['default' => new \Doctrine\DBAL\Schema\DefaultExpression\CurrentDate()], type: 'date')]
    private $date;

    #[ORM\Column(options: ['default' => new \Doctrine\DBAL\Schema\DefaultExpression\CurrentTimestamp()])]
    private ?\DateTimeImmutable $inferred = null;

    public function __construct(
        #[ORM\Column(type: 'datetime_immutable', options: ['default' => new \Doctrine\DBAL\Schema\DefaultExpression\CurrentTimestamp()])]
        private \DateTimeImmutable $promoted,
    ) {
    }
}"#,
        );
    }

    #[test]
    fn skips_a_mismatched_or_unknown_type_and_a_fixed_default() {
        check(
            r#"<?php
use Doctrine\ORM\Mapping as ORM;

class Entity
{
    #[ORM\Column(type: 'string', options: ['default' => 'CURRENT_TIMESTAMP'])]
    private $label;

    #[ORM\Column(type: 'date', options: ['default' => 'CURRENT_TIMESTAMP'])]
    private $mismatched;

    #[ORM\Column(options: ['default' => 'CURRENT_TIMESTAMP'])]
    private $untyped;

    #[ORM\Column(type: 'datetime', options: ['default' => '2020-01-01 00:00:00'])]
    private $fixed;

    #[Other\Column(type: 'datetime', options: ['default' => 'CURRENT_TIMESTAMP'])]
    private $otherAttribute;
}"#,
            r#"<?php
use Doctrine\ORM\Mapping as ORM;

class Entity
{
    #[ORM\Column(type: 'string', options: ['default' => 'CURRENT_TIMESTAMP'])]
    private $label;

    #[ORM\Column(type: 'date', options: ['default' => 'CURRENT_TIMESTAMP'])]
    private $mismatched;

    #[ORM\Column(options: ['default' => 'CURRENT_TIMESTAMP'])]
    private $untyped;

    #[ORM\Column(type: 'datetime', options: ['default' => '2020-01-01 00:00:00'])]
    private $fixed;

    #[Other\Column(type: 'datetime', options: ['default' => 'CURRENT_TIMESTAMP'])]
    private $otherAttribute;
}"#,
        );
    }
}
