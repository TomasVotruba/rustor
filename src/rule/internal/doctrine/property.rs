//! Finds the properties of a class-like and reads what its methods write to them.

use std::collections::HashSet;

use php_parser::ast::{Node, StmtClass, StmtPropertyList};

use super::type_node::is_name;
use super::{ARRAY_COLLECTION_CLASS, COLLECTION_CLASS};
use crate::rule::internal::doctrine::doc_type::var_tag_type;
use crate::rule::internal::nodeutil::identifier_name;
use crate::rule::internal::nodewalk::{inspect, leading_token};
use crate::rule::internal::propertyinit::{this_property_name, variable_name};

/// A property statement or promoted parameter of a class-like.
pub struct DeclaredProperty<'t, 'a> {
    /// The property name without `$`.
    pub name: String,
    /// The property statement, none for a promoted parameter.
    pub list: Option<(&'t Node<'a>, &'t StmtPropertyList<'a>)>,
    pub r#type: Option<&'t Node<'a>>,
    /// The type its `@var` tag documents, empty when none.
    pub doc_type: String,
}

/// The property a class or trait declares under name, without its `$`, as a property statement or a promoted
/// constructor parameter.
pub fn find_property<'t, 'a>(class_like: Option<&'t Node<'a>>, name: &str) -> Option<DeclaredProperty<'t, 'a>> {
    let statements = match class_like? {
        Node::StmtClass(class) => class.stmts.as_deref(),
        Node::StmtTrait(declaration) => declaration.stmts.as_deref(),
        _ => return None,
    };
    for statement in statements.unwrap_or_default() {
        match statement {
            Node::StmtPropertyList(list) => {
                let declares = list.props.iter().flatten().any(|property| {
                    matches!(property, Node::StmtProperty(property) if variable_name(property.var.as_ref()) == Some(name))
                });
                if declares {
                    return Some(DeclaredProperty {
                        name: name.to_string(),
                        list: Some((statement, list)),
                        r#type: list.r#type.as_ref(),
                        doc_type: var_tag_type(leading_token(statement)),
                    });
                }
            }
            Node::StmtClassMethod(method) => {
                if !identifier_name(method.name.as_ref())
                    .is_some_and(|method| method.eq_ignore_ascii_case("__construct"))
                {
                    continue;
                }
                for parameter in method.params.iter().flatten() {
                    if let Node::Parameter(parameter) = parameter
                        && parameter
                            .modifiers
                            .as_ref()
                            .is_some_and(|modifiers| !modifiers.is_empty())
                        && variable_name(parameter.var.as_ref()) == Some(name)
                    {
                        return Some(DeclaredProperty {
                            name: name.to_string(),
                            list: None,
                            r#type: parameter.r#type.as_ref(),
                            doc_type: String::new(),
                        });
                    }
                }
            }
            _ => {}
        }
    }
    None
}

/// Whether every write of the property in the class stores a new ArrayCollection or a parameter typed Collection
/// or ArrayCollection.
pub fn writes_only_collections(class: &StmtClass<'_>, name: &str) -> bool {
    let mut safe = true;
    for statement in class.stmts.iter().flatten() {
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        let mut collection_parameters = HashSet::new();
        for parameter in method.params.iter().flatten() {
            if let Node::Parameter(parameter) = parameter
                && parameter.default_value.is_none()
                && (is_name(parameter.r#type.as_ref(), COLLECTION_CLASS)
                    || is_name(parameter.r#type.as_ref(), ARRAY_COLLECTION_CLASS))
            {
                collection_parameters.insert(variable_name(parameter.var.as_ref()).unwrap_or_default());
            }
        }
        let Some(body) = method.stmt.as_ref() else {
            continue;
        };
        inspect(body, &mut |node| {
            match node {
                Node::ExprAssign(assign) => {
                    if this_property_name(assign.var.as_ref()) == Some(name)
                        && !assign.expr.as_ref().is_some_and(is_new_collection)
                        && !variable_name(assign.expr.as_ref())
                            .is_some_and(|variable| collection_parameters.contains(variable))
                    {
                        safe = false;
                    }
                }
                Node::ExprAssignReference(_) | Node::ExprAssignCoalesce(_) => {
                    inspect(node, &mut |inner| {
                        if this_property_name(Some(inner)) == Some(name) {
                            safe = false;
                        }
                        safe
                    });
                }
                _ => {}
            }
            safe
        });
    }
    safe
}

fn is_new_collection(expr: &Node<'_>) -> bool {
    matches!(expr, Node::ExprNew(new) if is_name(new.class.as_ref(), ARRAY_COLLECTION_CLASS))
}
