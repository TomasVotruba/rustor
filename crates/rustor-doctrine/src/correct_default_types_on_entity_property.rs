//! Fixes a string or int default on a property mapped as a bool or int
//! Doctrine column. Unlike Rector it leaves alone a string that is not a plain
//! integer, and a property whose native type would not accept the corrected
//! default.

use php_parser::ast::{Node, StmtPropertyList};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::{type_members, type_to_string};
use rustor_base::rule::internal::docclass;
use rustor_base::rule::internal::doctrine::{COLUMN_CLASS, annotation_value, doc_annotation};
use rustor_base::rule::internal::doctrineannotation::Kind;
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::phpstring::decode;
use rustor_base::rule::internal::snippet;

/// Turns `private $isOld = '0';` mapped `@ORM\Column(type="boolean")` into
/// `= false`, and `private $count = '1';` mapped `@ORM\Column(type="integer")`
/// (smallint and bigint too) into `= 1`.
pub struct CorrectDefaultTypesOnEntityProperty;

impl Rule for CorrectDefaultTypesOnEntityProperty {
    fn name(&self) -> &'static str {
        "doctrine-correct-default-types-on-entity-property"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["column"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let imports = docclass::collect(root);
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let corrected = {
                let Node::StmtPropertyList(list) = &*node else {
                    return true;
                };
                let Some(first) = list.props.as_deref().and_then(<[Node<'_>]>::first) else {
                    return true;
                };
                let Node::StmtProperty(property) = first else {
                    return false;
                };
                let Some(default) = property.expr.as_ref() else {
                    return false;
                };
                let Some(annotation) = doc_annotation(node, &imports, &[COLUMN_CLASS]) else {
                    return false;
                };
                let Some(value) = annotation_value(&annotation, "type") else {
                    return false;
                };
                if value.kind != Kind::String && value.kind != Kind::Identifier {
                    return false;
                }
                let corrected = match value.text.as_str() {
                    "bool" | "boolean" => bool_default(default).filter(|_| admits(list, "bool")),
                    "int" | "integer" | "bigint" | "smallint" => int_default(default).filter(|_| admits(list, "int")),
                    _ => return false,
                };
                let Some(corrected) = corrected else {
                    return false;
                };
                corrected
            };
            let Node::StmtPropertyList(list) = node else {
                return false;
            };
            if let Some(Node::StmtProperty(property)) = list.props.as_mut().and_then(|props| props.first_mut())
                && let Some(default) = property.expr.as_ref()
                && let Some(replacement) = snippet::parse_expression(arena, &corrected)
            {
                property.expr = Some(snippet::replacement(arena, replacement, default));
                changed = true;
            }
            false
        });
        changed
    }
}

/// Casts a string or int default to bool, as PHP does.
fn bool_default(value: &Node<'_>) -> Option<String> {
    match value {
        Node::ScalarString(literal) => {
            let (decoded, _) = decode(literal.value.unwrap_or_default())?;
            Some((!decoded.is_empty() && decoded != b"0").to_string())
        }
        Node::ScalarLnumber(literal) => {
            let number = parse_int(&text(literal.value).replace('_', ""))?;
            Some((number != 0).to_string())
        }
        _ => None,
    }
}

/// Reads an integer literal the way Go's strconv.ParseInt does with base 0.
fn parse_int(literal: &str) -> Option<i64> {
    let lower = literal.to_ascii_lowercase();
    let (digits, radix) = if let Some(hex) = lower.strip_prefix("0x") {
        (hex, 16)
    } else if let Some(binary) = lower.strip_prefix("0b") {
        (binary, 2)
    } else if let Some(octal) = lower.strip_prefix("0o") {
        (octal, 8)
    } else if lower.len() > 1
        && let Some(octal) = lower.strip_prefix('0')
    {
        (octal, 8)
    } else {
        (lower.as_str(), 10)
    };
    if digits.is_empty() || digits.starts_with(['+', '-']) {
        return None;
    }
    i64::from_str_radix(digits, radix).ok()
}

/// Turns a string holding a plain integer into that integer.
fn int_default(value: &Node<'_>) -> Option<String> {
    let Node::ScalarString(literal) = value else {
        return None;
    };
    let (decoded, _) = decode(literal.value.unwrap_or_default())?;
    if decoded.is_empty() || !decoded.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let number: i64 = std::str::from_utf8(&decoded).ok()?.parse().ok()?;
    Some(number.to_string())
}

/// Whether the property's native type, if any, accepts a value of the scalar
/// type.
fn admits(list: &StmtPropertyList<'_>, scalar_type: &str) -> bool {
    let Some(type_node) = list.r#type.as_ref() else {
        return true;
    };
    type_members(&type_to_string(type_node))
        .iter()
        .any(|member| member == scalar_type || member == "mixed")
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&CorrectDefaultTypesOnEntityProperty, source, expected);
    }

    #[test]
    fn corrects_bool_and_int_defaults() {
        check(
            r#"<?php
use Doctrine\ORM\Mapping as ORM;

class User
{
    /**
     * @ORM\Column(name="is_old", type="boolean")
     */
    private $isOld = '0';

    /**
     * @ORM\Column(type="boolean")
     */
    private $isInt = 1;

    /**
     * @ORM\Column(type="smallint")
     */
    private $stav = '1';
}"#,
            r#"<?php
use Doctrine\ORM\Mapping as ORM;

class User
{
    /**
     * @ORM\Column(name="is_old", type="boolean")
     */
    private $isOld = false;

    /**
     * @ORM\Column(type="boolean")
     */
    private $isInt = true;

    /**
     * @ORM\Column(type="smallint")
     */
    private $stav = 1;
}"#,
        );
    }

    #[test]
    fn leaves_correct_constant_and_nullable_defaults_untouched() {
        check(
            r#"<?php
use Doctrine\ORM\Mapping as ORM;

class SkipAlready
{
    /**
     * @ORM\Column(type="integer")
     */
    private $stav = self::ONE;

    /**
     * @ORM\Column(type="boolean")
     */
    private $can = true;

    /**
     * @ORM\Column(type="integer", nullable=true)
     */
    private ?int $entityId = null;
}"#,
            r#"<?php
use Doctrine\ORM\Mapping as ORM;

class SkipAlready
{
    /**
     * @ORM\Column(type="integer")
     */
    private $stav = self::ONE;

    /**
     * @ORM\Column(type="boolean")
     */
    private $can = true;

    /**
     * @ORM\Column(type="integer", nullable=true)
     */
    private ?int $entityId = null;
}"#,
        );
    }

    #[test]
    fn leaves_a_non_integer_string_and_a_mismatching_native_type_untouched() {
        check(
            r#"<?php
use Doctrine\ORM\Mapping as ORM;

class SkipUnsafe
{
    /**
     * @ORM\Column(type="integer")
     */
    private $count = 'many';

    /**
     * @ORM\Column(type="bigint")
     */
    private string $total = '1';
}"#,
            r#"<?php
use Doctrine\ORM\Mapping as ORM;

class SkipUnsafe
{
    /**
     * @ORM\Column(type="integer")
     */
    private $count = 'many';

    /**
     * @ORM\Column(type="bigint")
     */
    private string $total = '1';
}"#,
        );
    }
}
