//! Finds the untyped private properties PHPStan infers as bool.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Node, StmtClass, StmtClassMethod};

use crate::rule::internal::boolexpr::{is_false, is_true};
use crate::rule::internal::docblock::{doc_comment, method_leading_token, parse, type_to_string};
use crate::rule::internal::propertyinit::{constructor, has_modifier, this_property_name, variable_name};
use crate::rule::internal::propertywrite;

/// The untyped private properties of a class whose only write is a top-level
/// constructor assignment from a bool parameter - declared `bool` natively or
/// by its `@param` tag - the type PHPStan infers for them. class_node must hold
/// the class.
pub fn bool_properties(class_node: &Node<'_>) -> HashSet<String> {
    let mut found = HashSet::new();
    let Node::StmtClass(class) = class_node else {
        return found;
    };
    let Some(constructor) = constructor(class) else {
        return found;
    };
    let writes = propertywrite::collect(class_node);
    if writes.computed {
        return found;
    }
    let untyped = untyped_private_properties(class);
    let bool_parameters = bool_parameters(constructor);
    let Some(Node::StmtStmtList(body)) = &constructor.stmt else {
        return found;
    };
    for statement in body.stmts.iter().flatten() {
        let Node::StmtExpression(expression) = statement else {
            continue;
        };
        let Some(Node::ExprAssign(assign)) = &expression.expr else {
            continue;
        };
        let Some(name) = this_property_name(assign.var.as_ref()) else {
            continue;
        };
        let assigned = variable_name(assign.expr.as_ref()).unwrap_or_default();
        if untyped.contains(name) && writes.counts.get(name) == Some(&1) && bool_parameters.contains(assigned) {
            found.insert(name.to_string());
        }
    }
    found
}

fn untyped_private_properties(class: &StmtClass<'_>) -> HashSet<String> {
    let mut names = HashSet::new();
    for statement in class.stmts.iter().flatten() {
        let Node::StmtPropertyList(list) = statement else {
            continue;
        };
        if list.r#type.is_some() || !has_modifier(list.modifiers.as_deref(), "private") {
            continue;
        }
        for property in list.props.iter().flatten() {
            if let Node::StmtProperty(property) = property
                && property.expr.is_none()
            {
                names.insert(variable_name(property.var.as_ref()).unwrap_or_default().to_string());
            }
        }
    }
    names
}

fn bool_parameters(method: &StmtClassMethod<'_>) -> HashSet<String> {
    let mut doc_types = HashMap::new();
    if let Some((_, comment)) = doc_comment(method_leading_token(method)) {
        for tag in parse(comment).params {
            doc_types.insert(tag.name.strip_prefix('$').unwrap_or(&tag.name).to_string(), tag.r#type);
        }
    }
    let mut names = HashSet::new();
    for parameter in method.params.iter().flatten() {
        let Node::Parameter(parameter) = parameter else {
            continue;
        };
        if parameter
            .modifiers
            .as_ref()
            .is_some_and(|modifiers| !modifiers.is_empty())
            || parameter.variadic_tkn.is_some()
            || parameter.ampersand_tkn.is_some()
        {
            continue;
        }
        let name = variable_name(parameter.var.as_ref()).unwrap_or_default();
        let type_text = match &parameter.r#type {
            Some(type_node) => type_to_string(type_node),
            None => doc_types.get(name).cloned().unwrap_or_default(),
        };
        if type_text.eq_ignore_ascii_case("bool")
            && parameter
                .default_value
                .as_ref()
                .is_none_or(|default| is_true(default) || is_false(default))
        {
            names.insert(name.to_string());
        }
    }
    names
}
