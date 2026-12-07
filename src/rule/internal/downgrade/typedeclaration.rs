//! Moves a native type declaration of a function-like into its docblock.

use php_parser::ast::{Arena, Node};

use crate::rule::internal::docblock::type_to_string;

use super::functiontype::{FunctionLike, remove_param_type};

/// Removes the native type_name declaration, nullable or not, from the
/// parameters and return of a function, method or closure, and adds the
/// `@param` or `@return` tag a function or method lacks for it. A closure gets
/// no docblock, as Rector prints none on it.
pub fn move_type_to_doc<'a>(arena: &'a Arena, node: &mut Node<'a>, type_name: &str) -> bool {
    if matches!(node, Node::ExprArrowFunction(_)) {
        return false;
    }
    let Some(mut function_like) = FunctionLike::new(node) else {
        return false;
    };
    let mut changed = false;
    for index in 0..function_like.params().len() {
        let doc_type = match &function_like.params()[index] {
            Node::Parameter(parameter) => parameter
                .r#type
                .as_ref()
                .and_then(|type_node| match_type(type_node, type_name)),
            _ => None,
        };
        let Some(doc_type) = doc_type else {
            continue;
        };
        function_like.document_param(index, &doc_type);
        if let Some(parameter) = function_like.param_mut(index) {
            remove_param_type(arena, parameter);
        }
        changed = true;
    }
    if let Some(doc_type) = function_like
        .return_type()
        .and_then(|return_type| match_type(return_type, type_name))
    {
        function_like.document_return(&doc_type);
        function_like.remove_return_type();
        changed = true;
    }
    function_like.write_tags(arena);
    changed
}

/// The doc type of a type_name declaration: the name, with `|null` when
/// nullable.
fn match_type(type_node: &Node<'_>, type_name: &str) -> Option<String> {
    let text: String = type_to_string(type_node)
        .split_whitespace()
        .collect::<String>()
        .to_lowercase();
    let mut nullable = text.starts_with('?');
    let mut rest = Vec::new();
    for member in text.strip_prefix('?').unwrap_or(&text).split('|') {
        if member == "null" {
            nullable = true;
            continue;
        }
        rest.push(member);
    }
    if rest.len() != 1 || rest[0] != type_name {
        return None;
    }
    if nullable {
        return Some(format!("{type_name}|null"));
    }
    Some(type_name.to_string())
}
