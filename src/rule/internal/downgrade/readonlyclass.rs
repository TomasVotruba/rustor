//! Moves a `readonly` class modifier onto the members it implies.

use php_parser::ast::{Arena, Identifier, IntoNode, Node, StmtClass, Vec};
use php_parser::token::TokenId;

use crate::rule::internal::nodeutil::text;
use crate::rule::internal::readonlymembers::{has_modifier, is_constructor};
use crate::rule::internal::tokens;

/// Drops the `readonly` class modifier and moves it onto each typed,
/// non-static property and promoted constructor parameter, reporting whether
/// the class was readonly.
pub fn downgrade_readonly_class<'a>(arena: &'a Arena, class: &mut StmtClass<'a>) -> bool {
    let Some(modifiers) = class.modifiers.as_mut() else {
        return false;
    };
    let Some(index) = modifier_index(modifiers, "readonly") else {
        return false;
    };
    let removed = match &modifiers[index] {
        Node::Identifier(identifier) => identifier.identifier_tkn,
        _ => None,
    };
    if index == 0
        && let Some(removed) = removed
    {
        let next_modifier = match modifiers.get_mut(1) {
            Some(Node::Identifier(modifier)) => Some(&mut modifier.identifier_tkn),
            _ => None,
        };
        let next = match next_modifier {
            Some(slot) => slot,
            None => &mut class.class_tkn,
        };
        if let Some(token) = *next {
            *next = Some(tokens::with_trivia(arena, token, removed.free_floating));
        }
    }
    if let Some(modifiers) = class.modifiers.as_mut() {
        modifiers.remove(index);
    }

    for statement in class.stmts.iter_mut().flatten() {
        match statement {
            Node::StmtPropertyList(member) => {
                let Some(modifiers) = member.modifiers.as_mut() else {
                    continue;
                };
                if member.r#type.is_none() || modifiers.is_empty() || modifier_index(modifiers, "static").is_some() {
                    continue;
                }
                add_readonly(arena, modifiers);
            }
            Node::StmtClassMethod(member) if is_constructor(member) => {
                for parameter in member.params.iter_mut().flatten() {
                    let Node::Parameter(parameter) = parameter else {
                        continue;
                    };
                    if parameter.r#type.is_none() {
                        continue;
                    }
                    if let Some(modifiers) = parameter.modifiers.as_mut()
                        && !modifiers.is_empty()
                    {
                        add_readonly(arena, modifiers);
                    }
                }
            }
            _ => {}
        }
    }
    true
}

fn modifier_index(modifiers: &[Node<'_>], name: &str) -> Option<usize> {
    modifiers.iter().position(
        |modifier| matches!(modifier, Node::Identifier(identifier) if text(identifier.value).eq_ignore_ascii_case(name)),
    )
}

/// Appends `readonly` to a modifier list that lacks it.
fn add_readonly<'a>(arena: &'a Arena, modifiers: &mut Vec<'a, Node<'a>>) {
    if has_modifier(Some(modifiers), "readonly") {
        return;
    }
    let token = tokens::with_trivia(
        arena,
        tokens::token(arena, TokenId::T_READONLY, "readonly"),
        tokens::whitespace(arena, " "),
    );
    modifiers.push(
        Identifier {
            identifier_tkn: Some(token),
            value: token.value,
            ..Default::default()
        }
        .node(arena),
    );
}
