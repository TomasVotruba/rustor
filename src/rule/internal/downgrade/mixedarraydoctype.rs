//! Spells a native type as Rector writes it into a docblock, `array` as
//! `mixed[]`.

use std::cmp::Ordering;

use php_parser::ast::Node;
use php_parser::visitor::nsresolver::resolved_name;

use crate::rule::internal::nodeutil::{name_text, text};

use super::typedoc::{keyword_type, union_rank};

/// Spells a native type the way Rector writes it into a docblock: class names
/// fully qualified, `self` as the enclosing class, `array` as `mixed[]`, `?T`
/// as `T|null`, and union members in PHPStan's order (`true` and `false` after
/// the rest, `null` last). None for `parent`, for `self` outside a named class,
/// or for a name it cannot resolve.
pub fn mixed_array_doc_type(type_node: &Node<'_>, self_class: &str) -> Option<String> {
    match type_node {
        Node::Nullable(nullable) => {
            let inner = native_type_doc_member(nullable.expr.as_ref()?, self_class)?;
            Some(format!("{inner}|null"))
        }
        Node::Union(union) => {
            let mut members = Vec::new();
            for member in union.types.iter().flatten() {
                members.push(native_type_doc_member(member, self_class)?);
            }
            members.sort_by(|left, right| {
                if native_type_doc_less(left, right) {
                    Ordering::Less
                } else if native_type_doc_less(right, left) {
                    Ordering::Greater
                } else {
                    Ordering::Equal
                }
            });
            Some(members.join("|"))
        }
        _ => native_type_doc_member(type_node, self_class),
    }
}

fn native_type_doc_member(type_node: &Node<'_>, self_class: &str) -> Option<String> {
    match type_node {
        Node::Identifier(identifier) => native_type_doc_keyword(text(identifier.value), self_class),
        Node::Intersection(intersection) => {
            let mut members = Vec::new();
            for member in intersection.types.iter().flatten() {
                members.push(native_type_doc_member(member, self_class)?);
            }
            Some(format!("({})", members.join("&")))
        }
        Node::Name(name)
            if name.parts.as_ref().is_some_and(|parts| parts.len() == 1)
                && is_native_type_keyword(&name_text(type_node)) =>
        {
            native_type_doc_keyword(&name_text(type_node), self_class)
        }
        Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_) => {
            let resolved = resolved_name(type_node)?;
            Some(format!("\\{}", resolved.strip_prefix('\\').unwrap_or(resolved)))
        }
        _ => None,
    }
}

fn native_type_doc_keyword(name: &str, self_class: &str) -> Option<String> {
    if name.eq_ignore_ascii_case("array") {
        return Some("mixed[]".to_string());
    }
    keyword_type(name, self_class)
}

/// Whether a name written as a type is a keyword, `self` and `parent`
/// included, rather than a class.
pub fn is_native_type_keyword(name: &str) -> bool {
    matches!(name.to_lowercase().as_str(), "parent" | "self" | "array") || native_type_doc_keyword(name, "").is_some()
}

/// Orders union members as PHPStan's UnionTypeHelper does.
fn native_type_doc_less(left: &str, right: &str) -> bool {
    let (left_rank, right_rank) = (union_rank(left), union_rank(right));
    if left_rank != right_rank {
        return left_rank < right_rank;
    }
    let (left_key, right_key) = (native_type_doc_sort_key(left), native_type_doc_sort_key(right));
    match left_key.to_lowercase().cmp(&right_key.to_lowercase()) {
        Ordering::Equal => left_key < right_key,
        compared => compared == Ordering::Less,
    }
}

/// The member as PHPStan describes it: a class without its leading `\`,
/// `mixed[]` as `array`.
fn native_type_doc_sort_key(member: &str) -> &str {
    if member == "mixed[]" {
        return "array";
    }
    member.strip_prefix('\\').unwrap_or(member)
}

#[cfg(test)]
mod tests {
    use php_parser::ast::Node;

    use super::mixed_array_doc_type;
    use crate::rule::internal::nodewalk::inspect;
    use crate::testing::with_root;

    fn doc_type(type_text: &str) -> Option<String> {
        let source = format!("<?php namespace App; class Holder {{ private {type_text} $value; }}");
        with_root(&source, |_, root| {
            let mut found = None;
            inspect(root, &mut |node| {
                if let Node::StmtPropertyList(list) = node {
                    found = Some(mixed_array_doc_type(list.r#type.as_ref().expect("type"), "App\\Holder"));
                }
                true
            });
            found.flatten()
        })
    }

    #[test]
    fn mixed_array_doc_type_spells_native_types() {
        let cases: [(&str, Option<&str>); 8] = [
            ("string", Some("string")),
            ("?string", Some("string|null")),
            ("array", Some("mixed[]")),
            ("Foo", Some("\\App\\Foo")),
            ("self", Some("\\App\\Holder")),
            ("Foo|Bar|false|null", Some("\\App\\Bar|\\App\\Foo|false|null")),
            ("string|int", Some("int|string")),
            ("parent", None),
        ];
        for (type_text, expected) in cases {
            assert_eq!(doc_type(type_text).as_deref(), expected, "{type_text}");
        }
    }
}
