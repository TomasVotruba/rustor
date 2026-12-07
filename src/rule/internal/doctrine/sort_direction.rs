//! Reads an order direction and builds the `SortDirection` case replacing it.

use php_parser::ast::{Arena, ExprClassConstFetch, Node};
use php_parser::visitor::nsresolver::resolved_name;

use crate::rule::internal::funccall::plain_string;
use crate::rule::internal::nodeutil::{identifier_name, name_text};
use crate::rule::internal::snippet;

/// Doctrine Collections' Order enum, whose case value is the direction string.
const ORDER_CLASS: &str = "Doctrine\\Common\\Collections\\Order";

/// The SortDirection case an order expression means: an 'asc' or 'desc' string
/// in any case, `Order::Ascending->value`, or a class constant named after the
/// direction (`Criteria::ASC`, `Order::Descending`) - mirroring Rector's
/// SortDirectionResolver. A SortDirection case is left alone.
pub fn sort_direction_case(expr: &Node<'_>) -> Option<&'static str> {
    let direction = match expr {
        Node::ScalarString(_) => plain_string(expr)?.to_lowercase(),
        Node::ExprPropertyFetch(fetch) => {
            let property = identifier_name(fetch.prop.as_ref());
            let Some(Node::ExprClassConstFetch(class_fetch)) = fetch.var.as_ref() else {
                return None;
            };
            if property != Some("value") || !class_name(class_fetch).eq_ignore_ascii_case(ORDER_CLASS) {
                return None;
            }
            return sort_direction_case(fetch.var.as_ref()?);
        }
        Node::ExprClassConstFetch(fetch) => {
            if class_name(fetch).eq_ignore_ascii_case("SortDirection") {
                return None;
            }
            let constant = identifier_name(fetch.r#const.as_ref())?.to_lowercase();
            constant.strip_suffix("ending").unwrap_or(&constant).to_string()
        }
        _ => return None,
    };
    match direction.as_str() {
        "asc" => Some("Ascending"),
        "desc" => Some("Descending"),
        _ => None,
    }
}

/// The resolved class a constant fetch reads from, without the leading
/// backslash.
fn class_name(fetch: &ExprClassConstFetch<'_>) -> String {
    let Some(class) = fetch.class.as_ref() else {
        return String::new();
    };
    let name = match resolved_name(class) {
        Some(name) => name.to_string(),
        None => name_text(class),
    };
    name.strip_prefix('\\').map(str::to_string).unwrap_or(name)
}

/// Builds `\SortDirection::<case>` to stand in for replaced, keeping its
/// leading trivia.
pub fn sort_direction_fetch<'a>(arena: &'a Arena, direction_case: &str, replaced: &Node<'a>) -> Option<Node<'a>> {
    let fetch = snippet::parse_expression(arena, &format!("\\SortDirection::{direction_case}"))?;
    Some(snippet::replacement(arena, fetch, replaced))
}
