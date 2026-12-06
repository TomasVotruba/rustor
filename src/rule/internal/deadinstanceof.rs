//! What the dead instanceof rules share: reading an `if` condition as a plain
//! or negated instanceof check, and proving a declared class type already
//! satisfies the checked class.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{ExprInstanceOf, Node, StmtClass, StmtClassMethod};
use php_parser::visitor::nsresolver::resolved_name;

use crate::classresolver::Registry;

use super::nodeutil::text;
use super::nodewalk::inspect;
use super::propertyinit;

/// Type keywords and relative class names, never a plain class to compare.
const RESERVED_NAMES: &[&str] = &[
    "self", "static", "parent", "object", "mixed", "iterable", "callable", "array", "string", "int", "float", "bool",
    "null", "false", "true", "void", "never",
];

/// The fully qualified name a plain class name resolves to.
pub fn class_name(name: Option<&Node<'_>>) -> Option<String> {
    let name = name?;
    let parts = match name {
        Node::Name(typed) => typed.parts.as_deref(),
        Node::NameFullyQualified(typed) => typed.parts.as_deref(),
        _ => return None,
    };
    let Some(Node::NamePart(last)) = parts.unwrap_or_default().last() else {
        return None;
    };
    if RESERVED_NAMES.contains(&text(last.value).to_lowercase().as_str()) {
        return None;
    }
    let resolved = resolved_name(name)?;
    Some(resolved.strip_prefix('\\').unwrap_or(resolved).to_string())
}

/// Whether a value of the declared class is always an instance of the checked
/// class: the same name, or a subtype the registry proves.
pub fn implies(declared: &str, checked: &str, class_registry: Option<&Registry>) -> bool {
    declared.eq_ignore_ascii_case(checked)
        || class_registry.is_some_and(|registry| registry.is_subtype_of(declared, checked))
}

/// Reads a condition as `$expr instanceof Class` or its negation, looking
/// through parentheses; the flag tells a negation.
pub fn match_condition<'t, 'a>(condition: Option<&'t Node<'a>>) -> Option<(&'t ExprInstanceOf<'a>, bool)> {
    let mut negated = false;
    let mut condition = condition?;
    loop {
        match condition {
            Node::ExprBrackets(typed) => condition = typed.expr.as_ref()?,
            Node::ExprBooleanNot(typed) => {
                if negated {
                    return None;
                }
                negated = true;
                condition = typed.expr.as_ref()?;
            }
            Node::ExprInstanceOf(typed) => return Some((typed, negated)),
            _ => return None,
        }
    }
}

/// Maps each property of a class that holds a value of its declared class
/// type whenever a method other than the constructor runs - or, untyped, of
/// the class the constructor assigns it, as Rector infers it: non-static,
/// private (or protected in a final class), never unset, promoted or assigned
/// by the constructor before anything can read it. The class must be final or
/// extended by nothing scanned, and use no trait, property hook or
/// Doctrine-style mapping; otherwise nothing is mapped.
pub fn initialized_property_types(class_node: &Node<'_>, class_registry: Option<&Registry>) -> HashMap<String, String> {
    let Node::StmtClass(class) = class_node else {
        return HashMap::new();
    };
    if propertyinit::has_hooks(class) || propertyinit::is_mapped(class_node) || uses_trait(class) {
        return HashMap::new();
    }
    let is_final = propertyinit::has_modifier(class.modifiers.as_deref(), "final");
    if !is_final && !propertyinit::is_unextended_concrete(class, class_registry) {
        return HashMap::new();
    }
    let mut types = initialized_types(class, is_final);
    if types.is_empty() {
        return types;
    }
    let Some(unset) = unset_properties(class_node) else {
        return HashMap::new();
    };
    types.retain(|name, _| !unset.contains(name));
    types
}

/// Maps each property that is always initialized after the constructor, and
/// declared a plain class type, to that class.
fn initialized_types(class: &StmtClass<'_>, is_final: bool) -> HashMap<String, String> {
    let mut types = HashMap::new();
    let visible = |modifiers: Option<&[Node<'_>]>| {
        if propertyinit::has_modifier(modifiers, "static") {
            return false;
        }
        propertyinit::has_modifier(modifiers, "private")
            || (is_final && propertyinit::has_modifier(modifiers, "protected"))
    };

    let assigned = propertyinit::assigned_first(class);
    for statement in class.stmts.iter().flatten() {
        let Node::StmtPropertyList(property_list) = statement else {
            continue;
        };
        if !visible(property_list.modifiers.as_deref()) {
            continue;
        }
        let declared = class_name(property_list.r#type.as_ref());
        if declared.is_none() && property_list.r#type.is_some() {
            continue;
        }
        for property in property_list.props.iter().flatten() {
            let Node::StmtProperty(property) = property else {
                continue;
            };
            let Some(name) = propertyinit::variable_name(property.var.as_ref()) else {
                continue;
            };
            if !assigned.contains(name) {
                continue;
            }
            if let Some(declared) = &declared {
                types.insert(name.to_string(), declared.clone());
            } else if property.expr.is_none()
                && let Some(assigned_class) = constructor_assigned_class(class, name)
            {
                types.insert(name.to_string(), assigned_class);
            }
        }
    }

    if let Some(constructor) = propertyinit::constructor(class) {
        for parameter in constructor.params.iter().flatten() {
            let Node::Parameter(parameter) = parameter else {
                continue;
            };
            let modifiers = parameter.modifiers.as_deref();
            if modifiers.is_none_or(<[Node<'_>]>::is_empty) || !visible(modifiers) || parameter.default_value.is_some()
            {
                continue;
            }
            if let Some(declared) = class_name(parameter.r#type.as_ref())
                && let Some(name) = propertyinit::variable_name(parameter.var.as_ref())
            {
                types.insert(name.to_string(), declared);
            }
        }
    }
    types
}

/// The class an untyped property holds after the constructor's first
/// top-level `$this->name = ...` stores a `new Foo` or a constructor
/// parameter typed `Foo` that the constructor never writes, as Rector reads
/// the property's type from that assignment.
fn constructor_assigned_class(class: &StmtClass<'_>, name: &str) -> Option<String> {
    let constructor = propertyinit::constructor(class)?;
    let Some(Node::StmtStmtList(body)) = &constructor.stmt else {
        return None;
    };
    for statement in body.stmts.iter().flatten() {
        let Node::StmtExpression(expression) = statement else {
            continue;
        };
        let Some(Node::ExprAssign(assign)) = &expression.expr else {
            continue;
        };
        if propertyinit::this_property_name(assign.var.as_ref()) != Some(name) {
            continue;
        }
        return match &assign.expr {
            Some(Node::ExprNew(value)) => class_name(value.class.as_ref()),
            Some(value @ Node::ExprVariable(_)) => parameter_class(
                constructor,
                propertyinit::variable_name(Some(value)).unwrap_or_default(),
            ),
            _ => None,
        };
    }
    None
}

/// The class a by-value, non-variadic parameter without default is declared
/// as, when nothing in the method writes to it.
fn parameter_class(method: &StmtClassMethod<'_>, name: &str) -> Option<String> {
    for parameter in method.params.iter().flatten() {
        let Node::Parameter(parameter) = parameter else {
            continue;
        };
        if propertyinit::variable_name(parameter.var.as_ref()).unwrap_or_default() != name {
            continue;
        }
        if parameter.default_value.is_some()
            || parameter.ampersand_tkn.is_some()
            || parameter.variadic_tkn.is_some()
            || parameter
                .modifiers
                .as_ref()
                .is_some_and(|modifiers| !modifiers.is_empty())
        {
            return None;
        }
        let mut written = false;
        if let Some(body) = &method.stmt {
            inspect(body, &mut |node| {
                if let Node::ExprAssign(assign) = node
                    && propertyinit::variable_name(assign.var.as_ref()).unwrap_or_default() == name
                {
                    written = true;
                }
                !written
            });
        }
        if written {
            return None;
        }
        return class_name(parameter.r#type.as_ref());
    }
    None
}

/// Every property name an `unset()` in the class reaches, on any object, or
/// none when one unsets a property by a computed name.
fn unset_properties(class_node: &Node<'_>) -> Option<HashSet<String>> {
    let mut names = HashSet::new();
    let mut computed = false;
    inspect(class_node, &mut |node| {
        let Node::StmtUnset(unset) = node else {
            return true;
        };
        for variable in unset.vars.iter().flatten() {
            inspect(variable, &mut |child| {
                match child {
                    Node::ExprPropertyFetch(fetch) => match &fetch.prop {
                        Some(Node::Identifier(identifier)) => {
                            names.insert(text(identifier.value).to_string());
                        }
                        _ => computed = true,
                    },
                    Node::ExprNullsafePropertyFetch(_) => computed = true,
                    _ => {}
                }
                true
            });
        }
        false
    });
    (!computed).then_some(names)
}

fn uses_trait(class: &StmtClass<'_>) -> bool {
    class
        .stmts
        .iter()
        .flatten()
        .any(|statement| matches!(statement, Node::StmtTraitUse(_)))
}
