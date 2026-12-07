//! Spells a native type as Rector prints it in a docblock and writes the tag.

use std::cmp::Ordering;

use php_parser::ast::{Arena, Node};
use php_parser::token::{Token, TokenId};
use php_parser::visitor::nsresolver::resolved_name;

use crate::rule::internal::docblock::{ParsedDocblock, add_tags, doc_comment, parse};
use crate::rule::internal::nodeutil::name_text;
use crate::rule::internal::tokens;

/// Spells a native type the way Rector prints it in a docblock: class names
/// fully qualified, `self` as the enclosing class, union members sorted as
/// PHPStan sorts them (`false`/`true` then `null` last). None for a type it
/// cannot spell, such as `parent` or `self` outside a class.
pub fn sorted_doc_type(type_node: &Node<'_>, self_class: &str) -> Option<String> {
    match type_node {
        Node::Nullable(nullable) => {
            let inner = sorted_doc_type(nullable.expr.as_ref()?, self_class)?;
            Some(format!("{inner}|null"))
        }
        Node::Union(union) => {
            let mut members = Vec::new();
            for member in union.types.iter().flatten() {
                let text = sorted_doc_type(member, self_class)?;
                members.push(if matches!(member, Node::Intersection(_)) {
                    format!("({text})")
                } else {
                    text
                });
            }
            members.sort_by(|left, right| compare_union_members(left, right));
            Some(members.join("|"))
        }
        Node::Intersection(intersection) => {
            let mut members = Vec::new();
            for member in intersection.types.iter().flatten() {
                members.push(sorted_doc_type(member, self_class)?);
            }
            members.sort_by(|left, right| compare_strings(left, right));
            Some(members.join("&"))
        }
        Node::Identifier(identifier) => {
            keyword_type(crate::rule::internal::nodeutil::text(identifier.value), self_class)
        }
        Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_) => {
            if matches!(type_node, Node::Name(_)) {
                let name = name_text(type_node);
                if let Some(keyword) = keyword_type(&name, self_class) {
                    return Some(keyword);
                }
                if name.eq_ignore_ascii_case("parent") {
                    return None;
                }
            }
            let resolved = resolved_name(type_node).filter(|resolved| !resolved.is_empty())?;
            Some(format!("\\{}", resolved.strip_prefix('\\').unwrap_or(resolved)))
        }
        _ => None,
    }
}

/// The keyword types, lowercased.
pub(super) const KEYWORD_TYPES: [&str; 15] = [
    "int", "float", "string", "bool", "array", "callable", "iterable", "object", "mixed", "void", "never", "null",
    "false", "true", "static",
];

/// A keyword type, lowercased, `self` spelled as the enclosing class.
pub(super) fn keyword_type(name: &str, self_class: &str) -> Option<String> {
    let lowered = name.to_lowercase();
    if lowered == "self" {
        if self_class.is_empty() {
            return None;
        }
        return Some(format!("\\{}", self_class.strip_prefix('\\').unwrap_or(self_class)));
    }
    KEYWORD_TYPES.contains(&lowered.as_str()).then_some(lowered)
}

fn compare_union_members(left: &str, right: &str) -> Ordering {
    let compared = ordering_value(compare_strings(left, right)) + 4 * (union_rank(left) - union_rank(right));
    compared.cmp(&0)
}

fn ordering_value(ordering: Ordering) -> i32 {
    match ordering {
        Ordering::Less => -1,
        Ordering::Equal => 0,
        Ordering::Greater => 1,
    }
}

/// Orders the members PHPStan puts last: booleans, then null.
pub(super) fn union_rank(member: &str) -> i32 {
    match member {
        "null" => 2,
        "false" | "true" => 1,
        _ => 0,
    }
}

fn compare_strings(left: &str, right: &str) -> Ordering {
    let left_lowered = left.to_lowercase();
    let right_lowered = right.to_lowercase();
    let left_key = left_lowered.strip_prefix('\\').unwrap_or(&left_lowered);
    let right_key = right_lowered.strip_prefix('\\').unwrap_or(&right_lowered);
    left_key.cmp(right_key).then_with(|| left.cmp(right))
}

/// Writes the tag into the docblock on the carrier unless the docblock already
/// has one of its kind, as has tells. False when the tag is missing and cannot
/// be written, so the caller leaves the type alone.
pub fn add_doc_tag<'a>(
    arena: &'a Arena,
    carrier: Option<&mut &'a Token<'a>>,
    tag: &str,
    has: impl Fn(&ParsedDocblock) -> bool,
) -> bool {
    let Some(carrier) = carrier else {
        return false;
    };
    if let Some((_, comment)) = doc_comment(Some(carrier))
        && has(&parse(comment))
    {
        return true;
    }
    // the first statement of a file carries the open tag ahead of its docblock
    let free_floating = carrier.free_floating.unwrap_or_default();
    if let Some(open_tag) = free_floating.first()
        && open_tag.id == TokenId::T_OPEN_TAG
    {
        let mut rest: &'a Token<'a> = arena.alloc(Token {
            free_floating: Some(&free_floating[1..]),
            ..Token::default()
        });
        if !add_tags(arena, Some(&mut rest), &[tag]) {
            return false;
        }
        let mut trivia = vec![*open_tag];
        trivia.extend_from_slice(rest.free_floating.unwrap_or_default());
        let trivia: &'a [Token<'a>] = arena.alloc_slice_copy(&trivia);
        *carrier = tokens::with_trivia(arena, carrier, Some(trivia));
        return true;
    }
    add_tags(arena, Some(carrier), &[tag])
}

/// Whether the docblock carries a `@var` tag.
pub fn has_var(parsed: &ParsedDocblock) -> bool {
    !parsed.var_type.is_empty()
}

/// Whether the docblock carries a `@return` tag.
pub fn has_return(parsed: &ParsedDocblock) -> bool {
    parsed.return_tag.is_some()
}

/// A check for a `@param` tag naming the variable.
pub fn has_param(variable: &str) -> impl Fn(&ParsedDocblock) -> bool + '_ {
    move |parsed| {
        parsed
            .params
            .iter()
            .any(|param| param.name.trim_start_matches(['&', '.']) == variable)
    }
}

#[cfg(test)]
mod tests {
    use php_parser::ast::Node;

    use super::sorted_doc_type;
    use crate::testing::with_root;

    fn property_doc_type(type_text: &str) -> Option<String> {
        let source = format!("<?php namespace App; class Holder {{ private {type_text} $value; }}");
        with_root(&source, |_, root| {
            let mut found = None;
            crate::rule::internal::nodewalk::inspect(root, &mut |node| {
                if let Node::StmtPropertyList(list) = node {
                    found = Some(sorted_doc_type(list.r#type.as_ref().expect("type"), "App\\Holder"));
                }
                true
            });
            found.flatten()
        })
    }

    #[test]
    fn sorts_union_members() {
        assert_eq!(
            property_doc_type("null|Foo|false|int").as_deref(),
            Some("\\App\\Foo|int|false|null")
        );
        assert_eq!(property_doc_type("?self").as_deref(), Some("\\App\\Holder|null"));
        assert_eq!(property_doc_type("parent"), None);
    }
}
