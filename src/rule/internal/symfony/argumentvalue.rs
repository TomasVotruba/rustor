//! Reads and replaces argument values, and builds the constants passed as one.

use php_parser::ast::{
    Arena, Argument, ExprClassConstFetch, ExprConstFetch, IntoNode, Name, Node, Vec, is_reserved_type,
};
use php_parser::token::TokenId;
use php_parser::visitor::nsresolver::resolved_name;

use crate::rule::internal::nodeutil::{self, fully_qualified_name, identifier_name};
use crate::rule::internal::nodewalk::{leading_token, set_leading_trivia};
use crate::rule::internal::phpstring;
use crate::rule::internal::tokens;

/// The argument at position when it is passed positionally: not named, not spread, and no argument before it spread.
pub fn positional_argument<'t, 'a>(arguments: &'t [Node<'a>], position: usize) -> Option<&'t Argument<'a>> {
    if !positional_up_to(arguments, position) {
        return None;
    }
    match &arguments[position] {
        Node::Argument(argument) => Some(argument),
        _ => None,
    }
}

/// Like [`positional_argument`], with an argument the caller may change.
pub fn positional_argument_mut<'t, 'a>(arguments: &'t mut [Node<'a>], position: usize) -> Option<&'t mut Argument<'a>> {
    if !positional_up_to(arguments, position) {
        return None;
    }
    match &mut arguments[position] {
        Node::Argument(argument) => Some(argument),
        _ => None,
    }
}

fn positional_up_to(arguments: &[Node<'_>], position: usize) -> bool {
    position < arguments.len()
        && arguments[..=position].iter().all(|argument| {
            matches!(argument, Node::Argument(argument) if argument.variadic_tkn.is_none() && argument.name.is_none())
        })
}

/// Sets argument's value to replacement, moving the old value's leading trivia onto it.
pub fn replace_expr<'a>(arena: &'a Arena, argument: &mut Argument<'a>, mut replacement: Node<'a>) {
    if let Some(leading) = argument.expr.as_ref().and_then(leading_token)
        && leading_token(&replacement).is_some()
    {
        set_leading_trivia(arena, &mut replacement, leading.free_floating);
    }
    argument.expr = Some(replacement);
}

/// Builds `\ClassName::CONSTANT_NAME`.
pub fn class_constant<'a>(arena: &'a Arena, class_name: &str, constant_name: &str) -> Node<'a> {
    ExprClassConstFetch {
        class: Some(fully_qualified_name(arena, class_name, None)),
        double_colon_tkn: Some(tokens::token(arena, TokenId::T_PAAMAYIM_NEKUDOTAYIM, "::")),
        r#const: Some(nodeutil::identifier(arena, TokenId::T_STRING, constant_name)),
        ..Default::default()
    }
    .node(arena)
}

/// Builds a bare constant fetch such as `null` or `true`.
pub fn constant<'a>(arena: &'a Arena, name: &str) -> Node<'a> {
    let mut parts = Vec::new_in(arena);
    parts.push(nodeutil::name_part(arena, name, None));
    ExprConstFetch {
        r#const: Some(
            Name {
                parts: Some(parts),
                ..Default::default()
            }
            .node(arena),
        ),
        ..Default::default()
    }
    .node(arena)
}

/// The value of a string literal, or of a `Name::class` fetch resolved to its fully qualified name.
pub fn string_or_class_value(expr: &Node<'_>) -> Option<String> {
    match expr {
        Node::ScalarString(literal) => {
            if literal.minus_tkn.is_some() {
                return None;
            }
            let (value, _) = phpstring::decode(literal.value.unwrap_or_default())?;
            String::from_utf8(value).ok()
        }
        Node::ExprClassConstFetch(fetch) => class_constant_class(fetch),
        _ => None,
    }
}

/// The fully qualified class of a `Name::class` fetch.
pub fn class_constant_class(fetch: &ExprClassConstFetch<'_>) -> Option<String> {
    if !identifier_name(fetch.r#const.as_ref()).is_some_and(|constant| constant.eq_ignore_ascii_case("class")) {
        return None;
    }
    let class = fetch.class.as_ref()?;
    if !matches!(
        class,
        Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_)
    ) {
        return None;
    }
    let name = resolved_name(class)?;
    if is_reserved_type(name) || matches!(name.to_lowercase().as_str(), "self" | "static" | "parent") {
        return None;
    }
    Some(name.strip_prefix('\\').unwrap_or(name).to_string())
}
