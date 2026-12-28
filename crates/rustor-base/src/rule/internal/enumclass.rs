//! What the rules turning a MyCLabs or Spatie enum class into a native enum
//! share: which classes can become one, and building it.

use php_parser::ast::{
    Arena, Identifier, IntoNode, Node, ScalarLnumber, StmtClass, StmtClassMethod, StmtEnum, StmtEnumCase, Vec,
};
use php_parser::token::{Token, TokenId};
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use super::nodeutil::{identifier_name, text};
use super::tokens::{self, Trivia};
use super::{docblock, nodewalk};
use crate::classresolver::Registry;

/// Whether the class extends base directly and could stand as an enum: no
/// abstract and readonly modifiers to carry over, and no subclass - final, or
/// proven unextended by the registry.
pub fn convertible(class: &StmtClass<'_>, base: &str, registry: &Registry) -> bool {
    if class.name.is_none() {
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
    attributes_resolved_name(&class.attributes)
        .is_some_and(|class_name| registry.is_unique(class_name) && !registry.is_extended(class_name))
}

/// The enum standing in for the class, keeping its name, attributes, interfaces,
/// braces and leading whitespace. The class doc comment goes, as Rector drops it.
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
    let mut attr_groups = enum_attributes(arena, class.attr_groups.take());
    let enum_leading = match attr_groups.as_mut().and_then(|groups| groups.first_mut()) {
        Some(first) => {
            nodewalk::set_leading_trivia(arena, first, leading);
            let modifier = class.modifiers.iter().flatten().next();
            let keyword = modifier.and_then(nodewalk::leading_token).or(class.class_tkn);
            keyword.and_then(|token| token.free_floating)
        }
        None => leading,
    };
    let implements = enum_interfaces(arena, class.implements.take(), &statements);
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
        attr_groups,
        enum_tkn: Some(tokens::with_trivia(
            arena,
            tokens::token(arena, TokenId::T_ENUM, "enum"),
            enum_leading,
        )),
        name: class.name.take(),
        colon_tkn,
        r#type: scalar,
        implements_tkn: class.implements_tkn.filter(|_| implements.is_some()),
        implements_separator_tkns: implements.as_ref().map(|names| commas(arena, names.len() - 1)),
        implements,
        open_curly_bracket_tkn: class.open_curly_bracket_tkn,
        stmts: Some(statements),
        close_curly_bracket_tkn: class.close_curly_bracket_tkn,
        ..Default::default()
    }
    .node(arena)
}

/// The attribute groups without AllowDynamicProperties, a fatal error on an enum.
fn enum_attributes<'a>(arena: &'a Arena, groups: Option<Vec<'a, Node<'a>>>) -> Option<Vec<'a, Node<'a>>> {
    let mut kept = Vec::new_in(arena);
    for mut group_node in groups.into_iter().flatten() {
        if let Node::AttributeGroup(group) = &mut group_node {
            let mut attributes = Vec::new_in(arena);
            let mut dropped = false;
            for mut attribute in group.attrs.take().into_iter().flatten() {
                let name = match &attribute {
                    Node::Attribute(attribute) => attribute.name.as_ref(),
                    _ => None,
                };
                if is_class(name, "AllowDynamicProperties") {
                    dropped = true;
                    continue;
                }
                if dropped && attributes.is_empty() {
                    nodewalk::set_leading_trivia(arena, &mut attribute, None);
                }
                attributes.push(attribute);
            }
            if attributes.is_empty() {
                continue;
            }
            if dropped {
                group.separator_tkns = Some(commas(arena, attributes.len() - 1));
            }
            group.attrs = Some(attributes);
        }
        kept.push(group_node);
    }
    (!kept.is_empty()).then_some(kept)
}

/// The interfaces an enum may implement: not Stringable, and JsonSerializable only with a method of its own, as the
/// parent class declaring it goes.
fn enum_interfaces<'a>(
    arena: &'a Arena,
    interfaces: Option<Vec<'a, Node<'a>>>,
    statements: &[Node<'a>],
) -> Option<Vec<'a, Node<'a>>> {
    let serializes = statements.iter().any(|statement| match statement {
        Node::StmtTraitUse(_) => true,
        Node::StmtClassMethod(method) => {
            identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("jsonSerialize"))
        }
        _ => false,
    });
    let mut kept = Vec::new_in(arena);
    for mut name in interfaces.into_iter().flatten() {
        if is_class(Some(&name), "Stringable") || (!serializes && is_class(Some(&name), "JsonSerializable")) {
            continue;
        }
        if kept.is_empty() {
            nodewalk::set_leading_trivia(arena, &mut name, space(arena));
        }
        kept.push(name);
    }
    (!kept.is_empty()).then_some(kept)
}

fn is_class(name: Option<&Node<'_>>, class_name: &str) -> bool {
    name.and_then(resolved_name)
        .is_some_and(|resolved| resolved.trim_start_matches('\\').eq_ignore_ascii_case(class_name))
}

fn commas<'a>(arena: &'a Arena, count: usize) -> Vec<'a, &'a Token<'a>> {
    let mut separators = Vec::new_in(arena);
    for _ in 0..count {
        separators.push(tokens::char_token(arena, b','));
    }
    separators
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
