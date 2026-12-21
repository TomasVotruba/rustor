//! Replaces a Doctrine `#[Column(type: '...')]` string with the matching `\Doctrine\DBAL\Types\Types` constant.

use php_parser::ast::{Arena, Attribute, Node};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::{COLUMN_CLASS, is_attribute};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::phpstring::decode;
use rustor_base::rule::internal::snippet::{parse_expression, replacement};

const TYPE_TO_CONSTANT: [(&str, &str); 25] = [
    ("array", "ARRAY"),
    ("ascii_string", "ASCII_STRING"),
    ("bigint", "BIGINT"),
    ("binary", "BINARY"),
    ("blob", "BLOB"),
    ("boolean", "BOOLEAN"),
    ("date", "DATE_MUTABLE"),
    ("date_immutable", "DATE_IMMUTABLE"),
    ("dateinterval", "DATEINTERVAL"),
    ("datetime", "DATETIME_MUTABLE"),
    ("datetime_immutable", "DATETIME_IMMUTABLE"),
    ("datetimetz", "DATETIMETZ_MUTABLE"),
    ("datetimetz_immutable", "DATETIMETZ_IMMUTABLE"),
    ("decimal", "DECIMAL"),
    ("float", "FLOAT"),
    ("guid", "GUID"),
    ("integer", "INTEGER"),
    ("json", "JSON"),
    ("object", "OBJECT"),
    ("simple_array", "SIMPLE_ARRAY"),
    ("smallint", "SMALLINT"),
    ("string", "STRING"),
    ("text", "TEXT"),
    ("time", "TIME_MUTABLE"),
    ("time_immutable", "TIME_IMMUTABLE"),
];

/// Turns `#[Column(type: 'string')]` on a property or promoted parameter into
/// `#[Column(type: \Doctrine\DBAL\Types\Types::STRING)]`.
pub struct ColumnTypeToTypesConstant;

impl Rule for ColumnTypeToTypesConstant {
    fn name(&self) -> &'static str {
        "doctrine-column-type-to-types-constant"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["column"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let groups = match node {
                Node::StmtPropertyList(typed) => typed.attr_groups.as_mut(),
                Node::Parameter(typed) => typed.attr_groups.as_mut(),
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
                        changed |= replace_type(arena, attribute);
                    }
                }
            }
            true
        });
        changed
    }
}

fn replace_type<'a>(arena: &'a Arena, attribute: &mut Attribute<'a>) -> bool {
    let Some(Node::Argument(argument)) = attribute.args.iter_mut().flatten().find(|argument| {
        matches!(argument, Node::Argument(argument) if identifier_name(argument.name.as_ref()) == Some("type"))
    }) else {
        return false;
    };
    let Some(literal) = argument.expr.as_mut() else {
        return false;
    };
    let Node::ScalarString(string) = &*literal else {
        return false;
    };
    let Some((value, _)) = decode(string.value.unwrap_or_default()) else {
        return false;
    };
    let Some((_, constant)) = TYPE_TO_CONSTANT
        .iter()
        .find(|(name, _)| name.as_bytes() == value.as_slice())
    else {
        return false;
    };
    let Some(fetch) = parse_expression(arena, &format!("\\Doctrine\\DBAL\\Types\\Types::{constant}")) else {
        return false;
    };
    let replaced = replacement(arena, fetch, literal);
    *literal = replaced;
    true
}

#[cfg(test)]
mod tests {
    use super::ColumnTypeToTypesConstant;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&ColumnTypeToTypesConstant, source, expected);
    }

    #[test]
    fn replaces_known_column_types_on_properties() {
        check(
            r#"<?php
use Doctrine\ORM\Mapping as ORM;
class SomeColumn
{
    #[ORM\Column(type: 'string', length: 255)]
    private $name;

    #[ORM\Column(type: 'datetime_immutable')]
    private $createdAt;
}"#,
            r#"<?php
use Doctrine\ORM\Mapping as ORM;
class SomeColumn
{
    #[ORM\Column(type: \Doctrine\DBAL\Types\Types::STRING, length: 255)]
    private $name;

    #[ORM\Column(type: \Doctrine\DBAL\Types\Types::DATETIME_IMMUTABLE)]
    private $createdAt;
}"#,
        );
    }

    #[test]
    fn replaces_the_type_on_a_promoted_parameter() {
        check(
            r#"<?php
use Doctrine\ORM\Mapping\Column;
class PromotedParam
{
    public function __construct(
        #[Column(type: 'integer')]
        private int $count
    ) {
    }
}"#,
            r#"<?php
use Doctrine\ORM\Mapping\Column;
class PromotedParam
{
    public function __construct(
        #[Column(type: \Doctrine\DBAL\Types\Types::INTEGER)]
        private int $count
    ) {
    }
}"#,
        );
    }

    #[test]
    fn leaves_an_unknown_type_and_another_attribute_untouched() {
        check(
            r#"<?php
use Doctrine\ORM\Mapping as ORM;
class SkipUnknownType
{
    #[ORM\Column(type: 'uuid')]
    private $id;

    #[ORM\JoinColumn(name: 'string')]
    private $other;

    #[Column(type: 'string')]
    private $notDoctrine;
}"#,
            r#"<?php
use Doctrine\ORM\Mapping as ORM;
class SkipUnknownType
{
    #[ORM\Column(type: 'uuid')]
    private $id;

    #[ORM\JoinColumn(name: 'string')]
    private $other;

    #[Column(type: 'string')]
    private $notDoctrine;
}"#,
        );
    }
}
