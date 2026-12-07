//! Documents a native type in a `@var` tag.

use php_parser::ast::{Arena, Node};
use php_parser::token::Token;

use crate::rule::internal::docblock::{count_tags, doc_comment};

use super::typedoc::{add_doc_tag, has_var};
use super::writtenorderdoctype::written_order_doc_type;

/// Writes the native type as a `@var` tag on the carrier's docblock, keeping a
/// `@var` already there, and reports whether the type may be dropped.
pub fn document_var<'a>(arena: &'a Arena, carrier: Option<&mut &'a Token<'a>>, type_node: &Node<'_>) -> bool {
    if let Some((_, comment)) = doc_comment(carrier.as_deref().copied())
        && count_tags(comment, "@var") > 0
    {
        return true;
    }
    let Some(type_text) = written_order_doc_type(type_node) else {
        return false;
    };
    add_doc_tag(arena, carrier, &format!("@var {type_text}"), has_var)
}
