//! What the rules turning a MyCLabs or Spatie enum class into a native enum
//! share: which classes can become one, and building it.

use php_parser::ast::{
    Arena, Identifier, IntoNode, Node, ScalarLnumber, StmtClass, StmtClassMethod, StmtEnum, StmtEnumCase, Vec,
};
use php_parser::token::TokenId;
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use super::nodeutil::text;
use super::tokens::{self, Trivia};
use super::{docblock, nodewalk};
use crate::classresolver::Registry;

/// Whether the class extends base directly and could stand as an enum: no
/// interfaces, attributes or abstract and readonly modifiers to carry over,
/// and no subclass - final, or proven unextended by the registry.
pub fn convertible(class: &StmtClass<'_>, base: &str, registry: &Registry) -> bool {
    if class.name.is_none()
        || !class.implements.as_deref().unwrap_or_default().is_empty()
        || !class.attr_groups.as_deref().unwrap_or_default().is_empty()
    {
        return false;
    }
    let Some(extends) = class.extends.as_ref().and_then(resolved_name) else {
        return false;
    };
    if !extends.trim_start_matches('\\').eq_ignore_ascii_case(base) {
        return false;
    }
    let mut is_final = false;
    for modifier in class.modifiers.as_deref().unwrap_or_default() {
        let Node::Identifier(identifier) = modifier else {
            return false;
        };
        if !text(identifier.value).eq_ignore_ascii_case("final") {
            return false;
        }
        is_final = true;
    }
    if is_final {
        return true;
    }
    attributes_resolved_name(&class.attributes).is_some_and(|class_name| {
        registry.is_unique(class_name) && !registry.extended_class_names().contains(class_name)
    })
}

/// The enum standing in for the class, keeping its name, braces and leading
/// whitespace. The class doc comment goes, as Rector drops it.
pub fn from_class<'a>(
    arena: &'a Arena,
    class: &mut StmtClass<'a>,
    leading: Trivia<'a>,
    scalar_type: &str,
    statements: Vec<'a, Node<'a>>,
) -> Node<'a> {
    let leading = leading.map(|free_floating| match docblock::comment_index(free_floating) {
        Some(doc_index) => &*arena.alloc_slice_copy(&docblock::remove_comment(free_floating, doc_index)),
        None => free_floating,
    });
    let mut colon_tkn = None;
    let mut scalar = None;
    if !scalar_type.is_empty() {
        colon_tkn = Some(tokens::with_trivia(
            arena,
            tokens::char_token(arena, b':'),
            space(arena),
        ));
        scalar = Some(identifier(arena, scalar_type, space(arena)));
    }
    StmtEnum {
        enum_tkn: Some(tokens::with_trivia(
            arena,
            tokens::token(arena, TokenId::T_ENUM, "enum"),
            leading,
        )),
        name: class.name.take(),
        colon_tkn,
        r#type: scalar,
        open_curly_bracket_tkn: class.open_curly_bracket_tkn,
        stmts: Some(statements),
        close_curly_bracket_tkn: class.close_curly_bracket_tkn,
        ..Default::default()
    }
    .node(arena)
}

/// Builds `case NAME = value;` after the given leading trivia.
pub fn case<'a>(arena: &'a Arena, name: &str, mut value: Node<'a>, leading: Trivia<'a>) -> Node<'a> {
    nodewalk::set_leading_trivia(arena, &mut value, space(arena));
    StmtEnumCase {
        case_tkn: Some(tokens::with_trivia(
            arena,
            tokens::token(arena, TokenId::T_CASE, "case"),
            leading,
        )),
        name: Some(identifier(arena, name, space(arena))),
        equal_tkn: Some(tokens::with_trivia(
            arena,
            tokens::char_token(arena, b'='),
            space(arena),
        )),
        expr: Some(value),
        semi_colon_tkn: Some(tokens::char_token(arena, b';')),
        ..Default::default()
    }
    .node(arena)
}

/// Whether an enum may declare the method: of the magic methods only __call,
/// __callStatic and __invoke.
pub fn allows_method(method: &StmtClassMethod<'_>) -> bool {
    let Some(Node::Identifier(identifier)) = method.name.as_ref() else {
        return false;
    };
    let name = text(identifier.value).to_ascii_lowercase();
    !name.starts_with("__") || name == "__call" || name == "__callstatic" || name == "__invoke"
}

/// Builds an integer literal written as digits.
pub fn int_literal<'a>(arena: &'a Arena, digits: &str) -> Node<'a> {
    let token = tokens::token(arena, TokenId::T_LNUMBER, digits);
    ScalarLnumber {
        number_tkn: Some(token),
        value: token.value,
        ..Default::default()
    }
    .node(arena)
}

fn identifier<'a>(arena: &'a Arena, name: &str, trivia: Trivia<'a>) -> Node<'a> {
    let token = tokens::with_trivia(arena, tokens::token(arena, TokenId::T_STRING, name), trivia);
    Identifier {
        identifier_tkn: Some(token),
        value: token.value,
        ..Default::default()
    }
    .node(arena)
}

fn space<'a>(arena: &'a Arena) -> Trivia<'a> {
    tokens::whitespace(arena, " ")
}
