//! Finds the method names a class reaches only through calls on an object of
//! another class.

use std::collections::HashSet;

use php_parser::ast::{Node, StmtClass};
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use super::data_providers;
use rustor_base::methodusage;
use rustor_base::rule::internal::docclass::Imports;
use rustor_base::rule::internal::scope::{self, Scope};
use rustor_base::rule::internal::types::{FileTypes, Types};
use rustor_base::rule::internal::{docblock, localvalue, nodeutil, nodewalk};

/// The lowercased method names the class reaches only through
/// `$this->other->name()` where the property is typed, natively or by `@var`,
/// with another class, or a `[$other, 'name']` callable. Only for a final class
/// that extends and implements nothing; any class without parents for a
/// parameter typed with an intersection lacking this class, as Rector does. A
/// name that also shows up as another call, a string or a `@dataProvider` tag
/// is not returned.
pub(super) fn foreign_only_names(class_node: &Node<'_>, imports: &Imports) -> HashSet<String> {
    let Node::StmtClass(class) = class_node else {
        return HashSet::new();
    };
    if class.extends.is_some()
        || class
            .implements
            .as_ref()
            .is_some_and(|implements| !implements.is_empty())
    {
        return HashSet::new();
    }
    let is_final = class.modifiers.iter().flatten().any(|modifier| {
        matches!(modifier, Node::Identifier(identifier) if nodeutil::text(identifier.value).eq_ignore_ascii_case("final"))
    });
    let Some(class_name) = attributes_resolved_name(&class.attributes) else {
        return HashSet::new();
    };
    let resolver = Types::new(FileTypes::alone(class_node), None);
    let foreign_receiver = |receiver: &Node<'_>, scope: &Scope<'_, '_>| {
        if is_final {
            is_foreign(&resolver, receiver, scope, class, class_name, imports)
        } else {
            intersection_parameter_types(receiver, scope).is_some_and(|types| is_other_class(&types, class_name))
        }
    };

    let mut foreign = HashSet::new();
    let mut own = HashSet::new();
    let mut foreign_callables = HashSet::new();
    scope::walk(class_node, &mut |node, scope| {
        let in_class = scope
            .class_like
            .is_some_and(|class_like| std::ptr::eq(class_like, class_node));
        if let Node::ExprArray(array) = node
            && let Some([Node::ExprArrayItem(caller), Node::ExprArrayItem(method)]) = array.items.as_deref()
            && caller.key.is_none()
            && method.key.is_none()
            && let (Some(caller), Some(method @ Node::ScalarString(_))) = (caller.val.as_ref(), method.val.as_ref())
            && in_class
            && foreign_receiver(caller, scope)
        {
            foreign_callables.insert(std::ptr::from_ref(method));
            return;
        }
        let (receiver, method) = match node {
            Node::ExprMethodCall(call) => (call.var.as_ref(), call.method.as_ref()),
            Node::ExprNullsafeMethodCall(call) => (call.var.as_ref(), call.method.as_ref()),
            Node::ExprStaticCall(call) => (None, call.call.as_ref()),
            _ => return,
        };
        let Some(name) = nodeutil::identifier_name(method) else {
            return;
        };
        let lower_name = name.to_lowercase();
        if let Some(receiver) = receiver
            && in_class
            && foreign_receiver(receiver, scope)
        {
            foreign.insert(lower_name);
            return;
        }
        own.insert(lower_name);
    });

    let mut literals = HashSet::new();
    nodewalk::inspect(class_node, &mut |node| {
        if let Node::ScalarString(literal) = node {
            let value = methodusage::string_literal_value(literal.value.unwrap_or_default()).to_lowercase();
            if foreign_callables.contains(&std::ptr::from_ref(node)) {
                foreign.insert(value);
                return true;
            }
            if let Some(index) = value.rfind("::") {
                literals.insert(value[index + 2..].to_string());
            }
            literals.insert(value);
        }
        true
    });
    for provider in data_providers(&nodewalk::comment_text(class_node)) {
        literals.insert(provider.to_lowercase());
    }

    foreign.retain(|name| !own.contains(name) && !literals.contains(name));
    foreign
}

/// Whether every class the receiver may hold is known and is not this class.
fn is_foreign<'t, 'a>(
    resolver: &Types<'_>,
    receiver: &Node<'_>,
    scope: &Scope<'t, 'a>,
    class: &StmtClass<'_>,
    class_name: &str,
    imports: &Imports,
) -> bool {
    let Some(types) = resolver
        .object_types(receiver, scope)
        .or_else(|| doc_property_type(receiver, class, imports))
    else {
        return false;
    };
    is_other_class(&types, class_name)
}

fn is_other_class(types: &[String], class_name: &str) -> bool {
    !types.is_empty()
        && types.iter().all(|type_name| {
            !type_name
                .strip_prefix('\\')
                .unwrap_or(type_name)
                .eq_ignore_ascii_case(class_name)
        })
}

/// The classes of a parameter typed with an intersection, which the function body never writes.
fn intersection_parameter_types(receiver: &Node<'_>, scope: &Scope<'_, '_>) -> Option<Vec<String>> {
    let Node::ExprVariable(variable) = receiver else {
        return None;
    };
    let name = nodeutil::identifier_name(variable.name.as_ref())?;
    let Some(Node::StmtClassMethod(method)) = scope.function else {
        return None;
    };
    let Some(Node::StmtStmtList(body)) = method.stmt.as_ref() else {
        return None;
    };
    let parameter = method.params.iter().flatten().find_map(|parameter| match parameter {
        Node::Parameter(parameter)
            if matches!(&parameter.var, Some(Node::ExprVariable(declared))
                if nodeutil::identifier_name(declared.name.as_ref()) == Some(name)) =>
        {
            Some(parameter)
        }
        _ => None,
    })?;
    if parameter.ampersand_tkn.is_some() || parameter.variadic_tkn.is_some() {
        return None;
    }
    let Some(Node::Intersection(intersection)) = parameter.r#type.as_ref() else {
        return None;
    };
    let (values, written) = localvalue::assigned_values_in(body.stmts.as_deref().unwrap_or_default(), name);
    if written || !values.is_empty() {
        return None;
    }
    intersection
        .types
        .iter()
        .flatten()
        .map(|member| resolved_name(member).map(str::to_string))
        .collect()
}

/// The class a `$this->property` fetch holds, read from the property's
/// single-class `@var` tag.
fn doc_property_type(receiver: &Node<'_>, class: &StmtClass<'_>, imports: &Imports) -> Option<Vec<String>> {
    let Node::ExprPropertyFetch(fetch) = receiver else {
        return None;
    };
    let Some(Node::ExprVariable(variable)) = fetch.var.as_ref() else {
        return None;
    };
    if nodeutil::identifier_name(variable.name.as_ref()) != Some("$this") {
        return None;
    }
    let property = nodeutil::identifier_name(fetch.prop.as_ref())?;
    for statement in class.stmts.iter().flatten() {
        let Node::StmtPropertyList(property_list) = statement else {
            continue;
        };
        let Some([Node::StmtProperty(declared)]) = property_list.props.as_deref() else {
            continue;
        };
        let Some(Node::ExprVariable(declared_variable)) = declared.var.as_ref() else {
            continue;
        };
        if nodeutil::identifier_name(declared_variable.name.as_ref()).unwrap_or_default() != format!("${property}") {
            continue;
        }
        let (_, comment) = docblock::doc_comment(docblock::property_leading_token(property_list))?;
        let [type_text] = var_tag_types(comment)[..] else {
            return None;
        };
        let fully_qualified = imports.resolve(type_text)?;
        if is_pseudo_type(&fully_qualified) {
            return None;
        }
        return Some(vec![fully_qualified]);
    }
    None
}

/// The types of the `@var Type` tags of a comment.
fn var_tag_types(comment: &str) -> Vec<&str> {
    let mut types = Vec::new();
    let mut rest = comment;
    while let Some(index) = rest.find("@var") {
        rest = &rest[index + "@var".len()..];
        let trimmed = rest.trim_start_matches(is_space);
        if trimmed.len() == rest.len() {
            continue;
        }
        let end = trimmed.find(is_space).unwrap_or(trimmed.len());
        if end == 0 {
            continue;
        }
        types.push(&trimmed[..end]);
        rest = &trimmed[end..];
    }
    types
}

fn is_space(character: char) -> bool {
    matches!(character, ' ' | '\t' | '\n' | '\r' | '\x0c')
}

/// Whether a docblock name stands for a type rather than a class, `self` and
/// `static` included.
fn is_pseudo_type(name: &str) -> bool {
    let last = name.rsplit('\\').next().unwrap_or(name).to_lowercase();
    [
        "self", "static", "this", "object", "mixed", "callable", "iterable", "array", "string", "int", "float", "bool",
        "null", "void", "never", "resource", "true", "false", "parent",
    ]
    .contains(&last.as_str())
}
