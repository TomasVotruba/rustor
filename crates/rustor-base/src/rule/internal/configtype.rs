//! Reads the PHPStan types a Rector configuration carries - dumped as value
//! objects like `{"@class": "PHPStan\\Type\\StringType"}` - and renders them as
//! native PHP type declarations. A type it cannot render faithfully is declined.

use php_parser::ast::{Arena, IntoNode, Node, Nullable, Union, Vec};
use php_parser::token::TokenId;
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;
use serde_json::Value;

use super::nodeutil::{fully_qualified_name, identifier, text};
use super::tokens;

const PHP71: u64 = 701;
const PHP72: u64 = 702;
const PHP80: u64 = 800;
const PHP81: u64 = 801;
const PHP82: u64 = 802;

/// The native type a PHPStan type class renders as.
fn builtin_type(class: &str) -> Option<&'static str> {
    Some(match class {
        "PHPStan\\Type\\StringType" => "string",
        "PHPStan\\Type\\IntegerType" => "int",
        "PHPStan\\Type\\FloatType" => "float",
        "PHPStan\\Type\\BooleanType" => "bool",
        "PHPStan\\Type\\ArrayType" => "array",
        "PHPStan\\Type\\IterableType" => "iterable",
        "PHPStan\\Type\\CallableType" => "callable",
        "PHPStan\\Type\\ObjectWithoutClassType" => "object",
        "PHPStan\\Type\\MixedType" => "mixed",
        "PHPStan\\Type\\VoidType" => "void",
        "PHPStan\\Type\\NeverType" => "never",
        "PHPStan\\Type\\NullType" => "null",
        _ => return None,
    })
}

/// The type names that are never class names.
fn is_keyword(name: &str) -> bool {
    matches!(
        name,
        "string"
            | "int"
            | "float"
            | "bool"
            | "array"
            | "iterable"
            | "callable"
            | "object"
            | "mixed"
            | "void"
            | "never"
            | "null"
            | "false"
            | "true"
            | "static"
            | "self"
            | "parent"
    )
}

/// A native type: its non-null members - lowercase keywords or class names
/// without a leading backslash - and whether null is allowed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Type {
    pub members: std::vec::Vec<String>,
    pub nullable: bool,
}

/// Where a type is declared.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum Position {
    #[default]
    Param,
    Return,
}

/// Reads a dumped PHPStan type, none when it has no native form.
pub fn parse(raw: &Value) -> Option<Type> {
    let class = raw.get("@class").and_then(Value::as_str).unwrap_or_default();
    match class {
        "PHPStan\\Type\\ObjectType" => {
            let class_name = raw.get("className").and_then(Value::as_str).unwrap_or_default();
            let class_name = class_name.strip_prefix('\\').unwrap_or(class_name);
            if class_name.is_empty() || is_keyword(&class_name.to_lowercase()) {
                return None;
            }
            return Some(Type {
                members: vec![class_name.to_string()],
                nullable: false,
            });
        }
        "Rector\\StaticTypeMapper\\ValueObject\\Type\\SimpleStaticType" => {
            return Some(Type {
                members: vec!["static".to_string()],
                nullable: false,
            });
        }
        "PHPStan\\Type\\UnionType" => {
            let mut union = Type::default();
            let items = raw.get("types").and_then(Value::as_array).map(|items| items.as_slice());
            for item in items.unwrap_or_default() {
                let member = parse(item)?;
                union.nullable = union.nullable || member.nullable;
                for name in member.members {
                    if !union.has(&name) {
                        union.members.push(name);
                    }
                }
            }
            return (!union.members.is_empty()).then_some(union);
        }
        "PHPStan\\Type\\Constant\\ConstantBooleanType" => {
            let value = raw.get("value").and_then(Value::as_bool)?;
            return Some(Type {
                members: vec![value.to_string()],
                nullable: false,
            });
        }
        _ => {}
    }

    let builtin = builtin_type(class)?;
    if builtin == "null" {
        return Some(Type {
            members: std::vec::Vec::new(),
            nullable: true,
        });
    }
    Some(Type {
        members: vec![builtin.to_string()],
        nullable: false,
    })
}

impl Type {
    /// Whether the type is the single keyword name, not nullable.
    pub fn is(&self, keyword: &str) -> bool {
        !self.nullable && self.members.len() == 1 && self.members[0] == keyword
    }

    fn has(&self, name: &str) -> bool {
        self.members.iter().any(|member| member.eq_ignore_ascii_case(name))
    }

    /// Whether two types allow the same members.
    pub fn equal(&self, other: &Type) -> bool {
        self.nullable == other.nullable && self.within(other) && other.within(self)
    }

    /// Whether every member of the type is provably a member of other, with no
    /// class hierarchy involved: a class only within the same class, object or
    /// mixed.
    pub fn within(&self, other: &Type) -> bool {
        if other.is("mixed") {
            return true;
        }
        if self.nullable && !other.nullable {
            return false;
        }
        self.members.iter().all(|member| {
            other.has(member)
                || (member == "array" && other.has("iterable"))
                || ((member == "true" || member == "false") && other.has("bool"))
                || (!is_keyword(member) && other.has("object"))
        })
    }

    /// Whether every member is a keyword, so [`Type::within`] decides the
    /// subtype relation without knowing any class hierarchy.
    pub fn is_builtin(&self) -> bool {
        self.members.iter().all(|member| is_keyword(member))
    }

    /// The source text of the type as a parameter, class names fully qualified, none when it cannot be declared.
    pub fn param_text(&self, php_version: Option<Version>) -> Option<String> {
        self.node(&Arena::new(), Position::Param, php_version)?;
        let members: std::vec::Vec<String> = self
            .members
            .iter()
            .map(|member| {
                if is_keyword(member) {
                    member.clone()
                } else {
                    format!("\\{member}")
                }
            })
            .collect();
        Some(match (members.as_slice(), self.nullable) {
            ([member], true) => format!("?{member}"),
            (members, true) => format!("{}|null", members.join("|")),
            (members, false) => members.join("|"),
        })
    }

    /// Renders the type in the given position, none when the position or the
    /// PHP version cannot declare it. No version means the latest.
    pub fn node<'a>(&self, arena: &'a Arena, position: Position, php_version: Option<Version>) -> Option<Node<'a>> {
        if self.members.is_empty() {
            return None;
        }
        for member in &self.members {
            if !supports(member, position, php_version) {
                return None;
            }
            if (self.members.len() > 1 || self.nullable) && matches!(member.as_str(), "mixed" | "void" | "never") {
                return None;
            }
        }

        if let [member] = self.members.as_slice() {
            // only read as a member of a union
            if matches!(member.as_str(), "false" | "true") {
                return None;
            }
            let node = member_node(arena, member);
            if !self.nullable {
                return Some(node);
            }
            if !at_least(php_version, PHP71) {
                return None;
            }
            return Some(
                Nullable {
                    question_tkn: Some(tokens::char_token(arena, b'?')),
                    expr: Some(node),
                    ..Default::default()
                }
                .node(arena),
            );
        }

        if !at_least(php_version, PHP80) {
            return None;
        }
        let mut members: std::vec::Vec<&str> = self.members.iter().map(String::as_str).collect();
        if self.nullable {
            members.push("null");
        }
        let mut types = Vec::new_in(arena);
        let mut separators = Vec::new_in(arena);
        for (index, member) in members.into_iter().enumerate() {
            if index > 0 {
                separators.push(tokens::char_token(arena, b'|'));
            }
            types.push(member_node(arena, member));
        }
        Some(
            Union {
                types: Some(types),
                separator_tkns: Some(separators),
                ..Default::default()
            }
            .node(arena),
        )
    }
}

/// Reads a declared type node, its class names resolved. None for a type it
/// cannot read, like an intersection or self.
pub fn describe(type_node: &Node<'_>) -> Option<Type> {
    match type_node {
        Node::Nullable(nullable) => {
            let mut inner = describe(nullable.expr.as_ref()?)?;
            inner.nullable = true;
            return Some(inner);
        }
        Node::Union(union) => {
            let mut described = Type::default();
            for item in union.types.iter().flatten() {
                let member = describe(item)?;
                described.nullable = described.nullable || member.nullable;
                described.members.extend(member.members);
            }
            return Some(described);
        }
        Node::Identifier(identifier) => return keyword_type(text(identifier.value)),
        Node::Name(name) => {
            if let [Node::NamePart(part)] = name.parts.as_deref().unwrap_or_default() {
                let value = text(part.value);
                if is_keyword(&value.to_lowercase()) {
                    return keyword_type(value);
                }
            }
        }
        _ => {}
    }

    let name = resolved_name(type_node)?;
    Some(Type {
        members: vec![name.strip_prefix('\\').unwrap_or(name).to_string()],
        nullable: false,
    })
}

fn keyword_type(name: &str) -> Option<Type> {
    let keyword = name.to_lowercase();
    match keyword.as_str() {
        "self" | "parent" => return None,
        "null" => {
            return Some(Type {
                members: std::vec::Vec::new(),
                nullable: true,
            });
        }
        _ => {}
    }
    if !is_keyword(&keyword) {
        return None;
    }
    Some(Type {
        members: vec![keyword],
        nullable: false,
    })
}

fn supports(member: &str, position: Position, php_version: Option<Version>) -> bool {
    match member {
        "void" => position == Position::Return && at_least(php_version, PHP71),
        "never" => position == Position::Return && at_least(php_version, PHP81),
        "static" => position == Position::Return && at_least(php_version, PHP80),
        "mixed" => at_least(php_version, PHP80),
        "iterable" | "null" => at_least(php_version, PHP71),
        "object" => at_least(php_version, PHP72),
        "true" => at_least(php_version, PHP82),
        _ => true,
    }
}

fn at_least(php_version: Option<Version>, minimum: u64) -> bool {
    php_version.is_none_or(|version| version.major * 100 + version.minor >= minimum)
}

fn member_node<'a>(arena: &'a Arena, member: &str) -> Node<'a> {
    if is_keyword(member) {
        return identifier(arena, TokenId::T_STRING, member);
    }
    fully_qualified_name(arena, member, None)
}

#[cfg(test)]
mod tests {
    use php_parser::ast::Arena;
    use php_parser::version::Version;

    use super::{Position, Type, parse};
    use crate::testing::print;

    fn rendered(raw: &str, position: Position, php_version: Option<Version>) -> String {
        let arena = Arena::new();
        let value: serde_json::Value = serde_json::from_str(raw).expect("json");
        parse(&value)
            .and_then(|parsed| parsed.node(&arena, position, php_version))
            .map(|node| print(&node).trim_start_matches("<?php ").to_string())
            .unwrap_or_default()
    }

    #[test]
    fn node() {
        let php74 = Some(Version::new(7, 4));
        let cases: [(&str, Position, Option<Version>, &str); 14] = [
            (
                r#"{"@class": "PHPStan\\Type\\StringType"}"#,
                Position::Param,
                None,
                "string",
            ),
            (
                r#"{"@class": "PHPStan\\Type\\ArrayType", "itemType": {"@class": "PHPStan\\Type\\MixedType"}}"#,
                Position::Param,
                None,
                "array",
            ),
            (
                r#"{"@class": "PHPStan\\Type\\ObjectType", "className": "Foo\\Bar"}"#,
                Position::Param,
                None,
                "\\Foo\\Bar",
            ),
            (
                r#"{"@class": "PHPStan\\Type\\UnionType", "types": [{"@class": "PHPStan\\Type\\NullType"}, {"@class": "PHPStan\\Type\\StringType"}]}"#,
                Position::Param,
                None,
                "?string",
            ),
            (
                r#"{"@class": "PHPStan\\Type\\UnionType", "types": [{"@class": "PHPStan\\Type\\IntegerType"}, {"@class": "PHPStan\\Type\\StringType"}, {"@class": "PHPStan\\Type\\NullType"}]}"#,
                Position::Param,
                None,
                "int|string|null",
            ),
            (
                r#"{"@class": "PHPStan\\Type\\UnionType", "types": [{"@class": "PHPStan\\Type\\IntegerType"}, {"@class": "PHPStan\\Type\\StringType"}]}"#,
                Position::Param,
                php74,
                "",
            ),
            (
                r#"{"@class": "Rector\\StaticTypeMapper\\ValueObject\\Type\\SimpleStaticType", "className": "Foo"}"#,
                Position::Return,
                None,
                "static",
            ),
            (
                r#"{"@class": "Rector\\StaticTypeMapper\\ValueObject\\Type\\SimpleStaticType", "className": "Foo"}"#,
                Position::Param,
                None,
                "",
            ),
            (r#"{"@class": "PHPStan\\Type\\VoidType"}"#, Position::Param, None, ""),
            (
                r#"{"@class": "PHPStan\\Type\\UnionType", "types": [{"@class": "PHPStan\\Type\\NullType"}, {"@class": "PHPStan\\Type\\MixedType"}]}"#,
                Position::Param,
                None,
                "",
            ),
            (
                r#"{"@class": "PHPStan\\Type\\Generic\\GenericObjectType", "types": []}"#,
                Position::Param,
                None,
                "",
            ),
            (
                r#"{"@class": "PHPStan\\Type\\Constant\\ConstantBooleanType", "value": false}"#,
                Position::Param,
                None,
                "",
            ),
            (
                r#"{"@class": "PHPStan\\Type\\UnionType", "types": [{"@class": "PHPStan\\Type\\StringType"}, {"@class": "PHPStan\\Type\\Constant\\ConstantBooleanType", "value": false}]}"#,
                Position::Return,
                None,
                "string|false",
            ),
            (
                r#"{"@class": "PHPStan\\Type\\UnionType", "types": [{"@class": "PHPStan\\Type\\StringType"}, {"@class": "PHPStan\\Type\\Constant\\ConstantBooleanType", "value": true}]}"#,
                Position::Return,
                Some(Version::new(8, 1)),
                "",
            ),
        ];
        for (raw, position, php_version, expected) in cases {
            assert_eq!(rendered(raw, position, php_version), expected, "{raw}");
        }
    }

    fn of(members: &[&str], nullable: bool) -> Type {
        Type {
            members: members.iter().map(|member| member.to_string()).collect(),
            nullable,
        }
    }

    #[test]
    fn within() {
        assert!(of(&["string"], false).within(&of(&["string"], false)));
        assert!(of(&["string"], false).within(&of(&["string"], true)));
        assert!(!of(&["string"], true).within(&of(&["string"], false)));
        assert!(of(&["Foo"], false).within(&of(&["mixed"], false)));
        assert!(of(&["array"], false).within(&of(&["iterable"], false)));
        assert!(of(&["Foo"], false).within(&of(&["object"], false)));
        assert!(!of(&["string"], false).within(&of(&["static"], false)));
    }
}
