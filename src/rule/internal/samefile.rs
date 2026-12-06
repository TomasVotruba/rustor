//! Resolves calls to the functions and classes declared in the same file, for
//! rules that need a callee's signature without reflection.

use std::collections::HashMap;

use php_parser::ast::{Node, StmtClass, StmtClassMethod, StmtFunction};

use super::nodeutil::identifier_name;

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

/// The functions and classes a file declares at its top level, by lowercase
/// name.
pub struct Declarations<'t, 'a> {
    pub functions: HashMap<String, &'t StmtFunction<'a>>,
    pub classes: HashMap<String, &'t StmtClass<'a>>,
}

/// The top-level declarations of a file with at most one namespace, none for
/// a file with several.
pub fn collect<'t, 'a>(root: &'t Node<'a>) -> Option<Declarations<'t, 'a>> {
    let Node::Root(file) = root else {
        return None;
    };
    let mut statements: std::vec::Vec<&'t Node<'a>> = file.stmts.iter().flatten().collect();
    let mut namespace_count = 0;
    for statement in file.stmts.iter().flatten() {
        if let Node::StmtNamespace(namespace) = statement {
            namespace_count += 1;
            statements.extend(namespace.stmts.iter().flatten());
        }
    }
    if namespace_count > 1 {
        return None;
    }

    let mut collected = Declarations {
        functions: HashMap::new(),
        classes: HashMap::new(),
    };
    for statement in statements {
        match statement {
            Node::StmtFunction(declaration) => {
                if let Some(name) = identifier_name(declaration.name.as_ref()) {
                    collected.functions.insert(name.to_lowercase(), &**declaration);
                }
            }
            Node::StmtClass(declaration) => {
                if let Some(name) = identifier_name(declaration.name.as_ref()) {
                    collected.classes.insert(name.to_lowercase(), &**declaration);
                }
            }
            _ => {}
        }
    }
    Some(collected)
}

/// The name of an unqualified one-part name.
pub fn unqualified_name<'a>(name: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::Name(name)) = name else {
        return None;
    };
    match name.parts.as_deref() {
        Some([Node::NamePart(part)]) => Some(super::nodeutil::text(part.value)),
        _ => None,
    }
}

/// Whether an expression is the `$this` variable.
pub fn is_this(expr: Option<&Node<'_>>) -> bool {
    matches!(expr, Some(Node::ExprVariable(variable)) if identifier_name(variable.name.as_ref()) == Some("$this"))
}
