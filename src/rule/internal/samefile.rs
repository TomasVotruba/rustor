//! Resolves calls to the functions and classes declared in the same file, for
//! rules that need a callee's signature without reflection.

use std::collections::HashMap;

use php_parser::ast::{Node, StmtClass, StmtClassMethod, StmtFunction};

use super::nodeutil::{identifier_name, text};

/// The method a class itself declares.
pub fn find_method<'t, 'a>(class: Option<&'t StmtClass<'a>>, method_name: &str) -> Option<&'t StmtClassMethod<'a>> {
    class?.stmts.iter().flatten().find_map(|statement| match statement {
        Node::StmtClassMethod(method)
            if identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case(method_name)) =>
        {
            Some(&**method)
        }
        _ => None,
    })
}

/// The top-level functions and classes of a file, by lowercased name.
#[derive(Default)]
pub struct Declarations<'t, 'a> {
    pub functions: HashMap<String, &'t StmtFunction<'a>>,
    pub classes: HashMap<String, &'t StmtClass<'a>>,
}

/// Indexes the functions and classes declared at the top level of a file with
/// at most one namespace, so an unqualified name resolves to them. A function
/// or class declared inside a condition may not exist.
pub fn collect<'t, 'a>(root: &'t Node<'a>) -> Option<Declarations<'t, 'a>> {
    let Node::Root(root) = root else {
        return None;
    };
    let top_level = root.stmts.as_deref().unwrap_or_default();
    let namespaces: Vec<&[Node<'a>]> = top_level
        .iter()
        .filter_map(|statement| match statement {
            Node::StmtNamespace(namespace) => Some(namespace.stmts.as_deref().unwrap_or_default()),
            _ => None,
        })
        .collect();
    if namespaces.len() > 1 {
        return None;
    }

    let mut collected = Declarations::default();
    for statement in top_level.iter().chain(namespaces.into_iter().flatten()) {
        match statement {
            Node::StmtFunction(function) => {
                if let Some(name) = identifier_name(function.name.as_ref()) {
                    collected.functions.insert(name.to_lowercase(), function);
                }
            }
            Node::StmtClass(class) => {
                if let Some(name) = identifier_name(class.name.as_ref()) {
                    collected.classes.insert(name.to_lowercase(), class);
                }
            }
            _ => {}
        }
    }
    Some(collected)
}

/// The single part of an unqualified name.
pub fn unqualified_name<'a>(name: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::Name(name)) = name else {
        return None;
    };
    match name.parts.as_deref().unwrap_or_default() {
        [Node::NamePart(part)] => Some(text(part.value)),
        _ => None,
    }
}
