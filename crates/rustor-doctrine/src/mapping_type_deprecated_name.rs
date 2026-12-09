//! Renames the "boolean", "integer" and "int_id" mapping types Doctrine MongoDB
//! ODM 2.1 deprecated to "bool" and "int" - port of Rector's
//! MappingTypeDeprecatedNameRector.

use std::collections::HashMap;

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::string_value;
use rustor_base::rule::internal::doctrine::{is_attribute, named_argument};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::tokens;

const ATTRIBUTE_CLASSES: [&str; 4] = [
    "Doctrine\\ODM\\MongoDB\\Mapping\\Annotations\\Field",
    "Doctrine\\ODM\\MongoDB\\Mapping\\Annotations\\Id",
    "Doctrine\\ODM\\MongoDB\\Mapping\\Attribute\\Field",
    "Doctrine\\ODM\\MongoDB\\Mapping\\Attribute\\Id",
];

/// Rewrites `#[ODM\Field(type: 'boolean')]` to `#[ODM\Field(type: 'bool')]`, on
/// the Field and Id attributes.
pub struct MappingTypeDeprecatedName;

impl Rule for MappingTypeDeprecatedName {
    fn name(&self) -> &'static str {
        "doctrine-mapping-type-deprecated-name"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        // type literals to rewrite, by string address, with the new type
        let mut renamed: HashMap<usize, &'static str> = HashMap::new();
        inspect(root, &mut |node| {
            let Node::Attribute(attribute) = node else {
                return true;
            };
            if !is_attribute(attribute, &ATTRIBUTE_CLASSES) {
                return true;
            }
            if let Some(argument) = named_argument(Some(&**attribute), "type")
                && let Some(literal @ Node::ScalarString(string)) = argument.expr.as_ref()
                && let Some(new_type) = string_value(literal).and_then(|value| new_type(&value))
            {
                renamed.insert(std::ptr::from_ref(&**string) as usize, new_type);
            }
            false
        });
        if renamed.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::ScalarString(literal) = node
                && let Some(new_type) = renamed.get(&(std::ptr::from_ref(&**literal) as usize))
            {
                let quoted = format!("'{new_type}'");
                changed = true;
                literal.value = Some(arena.alloc_str(&quoted).as_bytes());
                if let Some(token) = literal.string_tkn {
                    literal.string_tkn = Some(tokens::with_value(arena, token, &quoted));
                }
            }
            true
        });
        changed
    }
}

fn new_type(deprecated: &[u8]) -> Option<&'static str> {
    match deprecated {
        b"boolean" => Some("bool"),
        b"integer" | b"int_id" => Some("int"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&MappingTypeDeprecatedName, source, expected);
    }

    #[test]
    fn renames_deprecated_types() {
        check(
            r#"<?php
use Doctrine\ODM\MongoDB\Mapping\Attribute as ODM;

class Product
{
    #[ODM\Id(strategy: 'INCREMENT', type: 'int_id')]
    public $id;

    #[ODM\Field(type: "boolean")]
    public $isActive;

    #[ODM\Field(name: 'qty', type: 'integer')]
    public $quantity;
}
"#,
            r#"<?php
use Doctrine\ODM\MongoDB\Mapping\Attribute as ODM;

class Product
{
    #[ODM\Id(strategy: 'INCREMENT', type: 'int')]
    public $id;

    #[ODM\Field(type: 'bool')]
    public $isActive;

    #[ODM\Field(name: 'qty', type: 'int')]
    public $quantity;
}
"#,
        );
    }

    #[test]
    fn skips_other_types_positional_types_and_orm_columns() {
        check(
            r#"<?php
use Doctrine\ODM\MongoDB\Mapping\Annotations as ODM;
use Doctrine\ORM\Mapping as ORM;

class Product
{
    #[ODM\Field(type: 'string')]
    public $name;

    #[ODM\Field('count', 'integer')]
    public $positional;

    #[ORM\Column(type: 'integer')]
    public $count;
}
"#,
            r#"<?php
use Doctrine\ODM\MongoDB\Mapping\Annotations as ODM;
use Doctrine\ORM\Mapping as ORM;

class Product
{
    #[ODM\Field(type: 'string')]
    public $name;

    #[ODM\Field('count', 'integer')]
    public $positional;

    #[ORM\Column(type: 'integer')]
    public $count;
}
"#,
        );
    }
}
