//! Documents a union type, adds `#[\ReturnTypeWillChange]` and parses a type
//! written as code.

use php_parser::ast::{Arena, Node, Parameter, StmtClassMethod};
use php_parser::visitor::nsresolver::resolved_name;

use crate::rule::internal::docblock::method_leading_token_mut;
use crate::rule::internal::nodeutil::{has_attribute, identifier_name, name_text, text};
use crate::rule::internal::nodewalk::set_leading_trivia;
use crate::rule::internal::snippet::parse_statements;
use crate::rule::internal::tokens;

use super::mixedarraydoctype::mixed_array_doc_type;

/// The type names that name no class, lowercased.
const BUILTIN_TYPES: [&str; 17] = [
    "int", "float", "string", "bool", "false", "true", "null", "array", "callable", "iterable", "object", "mixed",
    "void", "never", "static", "self", "parent",
];

fn is_builtin(name: &str) -> bool {
    BUILTIN_TYPES.contains(&name.to_lowercase().as_str())
}

/// Renders a union type the way Rector documents it, as
/// [`mixed_array_doc_type`] spells it. A union PHPStan would fold into another
/// type is declined, as is one holding an intersection, `self`, `static` or
/// `parent`.
pub fn union_doc(union: &Node<'_>) -> Option<String> {
    let Node::Union(typed) = union else {
        return None;
    };
    let types = typed.types.as_deref().unwrap_or_default();
    let mut seen = std::collections::HashSet::new();
    for type_node in types {
        let (name, _) = type_name(type_node)?;
        if !seen.insert(name.to_lowercase()) {
            return None;
        }
    }
    let booleans = ["bool", "true", "false"]
        .iter()
        .filter(|name| seen.contains(**name))
        .count();
    let has = |name: &str| seen.contains(name);
    if booleans > 1
        || has("mixed")
        || has("parent")
        || has("self")
        || has("static")
        || (has("iterable") && has("array"))
        || (has("object") && types.len() - usize::from(has("null")) > 1)
    {
        return None;
    }
    mixed_array_doc_type(union, "")
}

/// Renders `T|null` as `?T`, a class fully qualified; none for any other union.
pub fn nullable_of(union: &Node<'_>) -> Option<String> {
    let Node::Union(typed) = union else {
        return None;
    };
    let types = typed.types.as_deref().unwrap_or_default();
    if types.len() != 2 {
        return None;
    }
    for (index, type_node) in types.iter().enumerate() {
        match type_name(type_node) {
            Some((name, _)) if name.eq_ignore_ascii_case("null") => {}
            _ => continue,
        }
        let (other, is_class) = type_name(&types[1 - index])?;
        let lower = other.to_lowercase();
        if is_class {
            return Some(format!("?\\{other}"));
        }
        if matches!(
            lower.as_str(),
            "null" | "false" | "true" | "mixed" | "void" | "never" | "static"
        ) {
            return None;
        }
        return Some(format!("?{lower}"));
    }
    None
}

/// The name of a single type, resolved to its fully qualified form when it
/// names a class, with whether it does.
fn type_name(type_node: &Node<'_>) -> Option<(String, bool)> {
    match type_node {
        Node::Identifier(identifier) => Some((text(identifier.value).to_string(), false)),
        Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_) => {
            if let Node::Name(name) = type_node
                && name.parts.as_ref().is_some_and(|parts| parts.len() == 1)
                && is_builtin(&name_text(type_node))
            {
                return Some((name_text(type_node), false));
            }
            let resolved = resolved_name(type_node)?;
            let resolved = resolved.strip_prefix('\\').unwrap_or(resolved);
            Some((resolved.to_string(), !is_builtin(resolved)))
        }
        _ => None,
    }
}

/// Puts `#[\ReturnTypeWillChange]` on its own line ahead of a method, unless
/// it carries the attribute already.
pub fn add_return_type_will_change<'a>(arena: &'a Arena, method: &mut StmtClassMethod<'a>) {
    if has_attribute(
        method.attr_groups.as_deref().unwrap_or_default(),
        "ReturnTypeWillChange",
    ) {
        return;
    }
    let Some(mut statements) = parse_statements(
        arena,
        "class Holder { #[\\ReturnTypeWillChange] public function holder() {} }",
    ) else {
        return;
    };
    let Some(Node::StmtClass(holder)) = statements.first_mut() else {
        return;
    };
    let Some(Node::StmtClassMethod(holder_method)) = holder.stmts.as_mut().and_then(|stmts| stmts.first_mut()) else {
        return;
    };
    let Some(groups) = holder_method.attr_groups.as_mut() else {
        return;
    };
    if groups.is_empty() {
        return;
    }
    let mut attribute = groups.remove(0);

    let indent = indentation_of_method(method);
    let Some(leading) = method_leading_token_mut(method) else {
        return;
    };
    set_leading_trivia(arena, &mut attribute, leading.free_floating);
    *leading = tokens::with_trivia(arena, leading, tokens::whitespace(arena, &format!("\n{indent}")));
    method
        .attr_groups
        .get_or_insert_with(|| php_parser::ast::Vec::new_in(arena))
        .insert(0, attribute);
}

/// The indentation of the line a method starts on, read off the token leading
/// it as `nodewalk::indentation` reads a node's.
fn indentation_of_method(method: &StmtClassMethod<'_>) -> String {
    let mut bytes = std::vec::Vec::new();
    let leading = crate::rule::internal::docblock::method_leading_token(method);
    for trivia in leading.and_then(|token| token.free_floating).unwrap_or_default() {
        bytes.extend_from_slice(trivia.bytes());
    }
    let Some(newline) = bytes.iter().rposition(|&byte| byte == b'\n') else {
        return String::new();
    };
    let indent = &bytes[newline + 1..];
    if !indent.iter().all(|&byte| byte == b' ' || byte == b'\t') {
        return String::new();
    }
    String::from_utf8_lossy(indent).into_owned()
}

/// Parses a type written as code.
pub fn parse_type<'a>(arena: &'a Arena, code: &str) -> Option<Node<'a>> {
    let mut statements = parse_statements(arena, &format!("function holder(): {code} {{}}"))?;
    let Some(Node::StmtFunction(function)) = statements.first_mut() else {
        return None;
    };
    function.return_type.take()
}

/// The variable name of a parameter, `$` included; empty when it has none.
pub(super) fn parameter_name(param: &Parameter<'_>) -> String {
    match &param.var {
        Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()).unwrap_or_default().to_string(),
        _ => String::new(),
    }
}
