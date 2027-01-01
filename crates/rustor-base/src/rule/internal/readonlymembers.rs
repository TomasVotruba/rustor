//! Checks and edits shared by the rules that turn a class whose properties are
//! all readonly into a `readonly class`.

use std::collections::HashSet;

use php_parser::ast::{Arena, Identifier, IntoNode, Node, StmtClass, StmtClassMethod, Vec};
use php_parser::token::TokenId;
use php_parser::visitor::nsresolver::attributes_resolved_name;

use super::memberaccess;
use super::nodeutil::text;
use super::nodewalk;
use super::tokens;

pub use super::nodeutil::has_modifier_in as has_modifier;

/// Whether the class may become readonly. Like Rector it requires every
/// property and promoted parameter to be readonly already, every constructor
/// parameter to be typed, and at least one property somewhere. Beyond Rector it
/// declines any parent, any trait that declares a property, reaches one the
/// class does not or cannot be read, and any `$this` property fetch the class
/// does not declare.
pub fn members(class: &StmtClass<'_>, member_collector: &memberaccess::Collector) -> bool {
    class.extends.is_none() && are_readonly(class, Some(member_collector))
}

/// [`members`] for a class whose parent, if any, the caller proved a readonly
/// class. Declines any trait.
pub fn members_below_readonly_parent(class: &StmtClass<'_>) -> bool {
    are_readonly(class, None)
}

fn are_readonly(class: &StmtClass<'_>, member_collector: Option<&memberaccess::Collector>) -> bool {
    if has_modifier(class.modifiers.as_deref(), "readonly") {
        return false;
    }

    let mut has_properties = false;
    let mut declared = HashSet::new();
    let mut has_constructor_params = false;
    let mut uses_trait = false;

    for statement in class.stmts.iter().flatten() {
        match statement {
            Node::StmtTraitUse(_) => uses_trait = true,
            Node::StmtPropertyList(member) => {
                if member.r#type.is_none()
                    || member.hooks.is_some()
                    || !has_modifier(member.modifiers.as_deref(), "readonly")
                {
                    return false;
                }
                for property in member.props.iter().flatten() {
                    let Node::StmtProperty(property) = property else {
                        return false;
                    };
                    let Some(name) = variable_name(property.var.as_ref()) else {
                        return false;
                    };
                    declared.insert(name);
                }
                has_properties = true;
            }
            Node::StmtClassMethod(member) => {
                if !is_constructor(member) {
                    continue;
                }
                for parameter in member.params.iter().flatten() {
                    let Node::Parameter(parameter) = parameter else {
                        return false;
                    };
                    if parameter.r#type.is_none() {
                        return false;
                    }
                    has_constructor_params = true;
                    if parameter.modifiers.as_deref().unwrap_or_default().is_empty() {
                        continue;
                    }
                    if !has_modifier(parameter.modifiers.as_deref(), "readonly") || parameter.hooks.is_some() {
                        return false;
                    }
                    let Some(name) = variable_name(parameter.var.as_ref()) else {
                        return false;
                    };
                    declared.insert(name);
                }
            }
            _ => {}
        }
    }

    if !has_properties && !has_constructor_params {
        return false;
    }
    if uses_trait {
        let (Some(member_collector), Some(class_fqn)) = (member_collector, attributes_resolved_name(&class.attributes))
        else {
            return false;
        };
        if !member_collector.traits_keep_to_properties(class_fqn, &declared) {
            return false;
        }
    }
    !fetches_undeclared_property(class, &declared)
}

/// Adds the `readonly` class modifier and drops the per-member modifiers it
/// makes redundant: on every property list and every promoted constructor
/// parameter.
pub fn make_readonly<'a>(arena: &'a Arena, class: &mut StmtClass<'a>) {
    add_readonly_modifier(arena, class);
    for statement in class.stmts.iter_mut().flatten() {
        match statement {
            Node::StmtPropertyList(member) => {
                if let Some(modifiers) = member.modifiers.as_mut() {
                    remove_readonly(arena, modifiers);
                }
            }
            Node::StmtClassMethod(member) if is_constructor(member) => {
                for parameter in member.params.iter_mut().flatten() {
                    if let Node::Parameter(parameter) = parameter
                        && let Some(modifiers) = parameter.modifiers.as_mut()
                        && !modifiers.is_empty()
                    {
                        remove_readonly(arena, modifiers);
                    }
                }
            }
            _ => {}
        }
    }
}

/// Whether the method is a constructor.
pub fn is_constructor(method: &StmtClassMethod<'_>) -> bool {
    matches!(&method.name, Some(Node::Identifier(identifier))
        if text(identifier.value).eq_ignore_ascii_case("__construct"))
}

/// Drops the `readonly` keyword from a modifier list. A lone `readonly` becomes
/// `public` instead, and a leading one hands its trivia to the next modifier.
pub fn remove_readonly<'a>(arena: &'a Arena, modifiers: &mut Vec<'a, Node<'a>>) {
    let Some(index) = modifiers.iter().position(|modifier| {
        matches!(modifier, Node::Identifier(identifier) if text(identifier.value).eq_ignore_ascii_case("readonly"))
    }) else {
        return;
    };
    if modifiers.len() == 1 {
        if let Node::Identifier(identifier) = &mut modifiers[0] {
            let public = tokens::token(arena, TokenId::T_PUBLIC, "public");
            identifier.value = public.value;
            if let Some(token) = identifier.identifier_tkn {
                identifier.identifier_tkn = Some(tokens::with_trivia(arena, public, token.free_floating));
            }
        }
        return;
    }
    let removed = modifiers.remove(index);
    if index == 0
        && let Node::Identifier(identifier) = &removed
        && let Some(token) = identifier.identifier_tkn
        && let Some(Node::Identifier(next)) = modifiers.first_mut()
        && let Some(next_token) = next.identifier_tkn
    {
        next.identifier_tkn = Some(tokens::with_trivia(arena, next_token, token.free_floating));
    }
}

/// Whether the class body fetches a `$this` property it does not declare, or
/// one whose name is computed. Nested classes have their own `$this`.
fn fetches_undeclared_property(class: &StmtClass<'_>, declared: &HashSet<String>) -> bool {
    let mut found = false;
    for statement in class.stmts.iter().flatten() {
        nodewalk::inspect(statement, &mut |node| {
            if found || matches!(node, Node::StmtClass(_)) {
                return false;
            }
            let (variable, property) = match node {
                Node::ExprPropertyFetch(fetch) => (fetch.var.as_ref(), fetch.prop.as_ref()),
                Node::ExprNullsafePropertyFetch(fetch) => (fetch.var.as_ref(), fetch.prop.as_ref()),
                _ => return true,
            };
            if variable_name(variable).as_deref() != Some("this") {
                return true;
            }
            match property {
                Some(Node::Identifier(identifier)) if declared.contains(text(identifier.value)) => true,
                _ => {
                    found = true;
                    false
                }
            }
        });
    }
    found
}

/// A plain variable's name without the `$`.
fn variable_name(node: Option<&Node<'_>>) -> Option<String> {
    let Some(Node::ExprVariable(variable)) = node else {
        return None;
    };
    let Some(Node::Identifier(identifier)) = &variable.name else {
        return None;
    };
    let name = text(identifier.value);
    Some(name.strip_prefix('$').unwrap_or(name).to_string())
}

/// Prints `readonly class`: the trivia before the `class` keyword moves onto
/// the new modifier, and `class` gets a single space.
pub fn add_readonly_modifier<'a>(arena: &'a Arena, class: &mut StmtClass<'a>) {
    let mut readonly = tokens::token(arena, TokenId::T_READONLY, "readonly");
    match class.class_tkn.as_mut() {
        Some(class_tkn) => {
            readonly = tokens::with_trivia(arena, readonly, class_tkn.free_floating);
            *class_tkn = tokens::with_trivia(arena, class_tkn, tokens::whitespace(arena, " "));
        }
        None => readonly = tokens::with_trivia(arena, readonly, tokens::whitespace(arena, " ")),
    }
    let identifier = Identifier {
        identifier_tkn: Some(readonly),
        value: readonly.value,
        ..Default::default()
    }
    .node(arena);
    match class.modifiers.as_mut() {
        Some(modifiers) => modifiers.push(identifier),
        None => {
            let mut modifiers = Vec::new_in(arena);
            modifiers.push(identifier);
            class.modifiers = Some(modifiers);
        }
    }
}
