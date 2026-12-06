//! Resolves calls to the functions and classes declared in the same file, for
//! rules that need a callee's signature without reflection.

use php_parser::ast::{Node, StmtClass, StmtClassMethod};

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

/// The top-level functions and classes of a file, by lowercased name.
pub struct Declarations<'t, 'a> {
    pub functions: std::collections::HashMap<String, &'t php_parser::ast::StmtFunction<'a>>,
    pub classes: std::collections::HashMap<String, &'t StmtClass<'a>>,
}

/// Indexes the functions and classes declared at the top level of a file with
/// at most one namespace, so an unqualified name resolves to them. A function
/// or class declared inside a condition may not exist.
pub fn collect<'t, 'a>(root: &'t Node<'a>) -> Option<Declarations<'t, 'a>> {
    let Node::Root(root) = root else {
        return None;
    };
    let top_level = root.stmts.as_deref().unwrap_or_default();
    let mut statements: Vec<&'t Node<'a>> = top_level.iter().collect();
    let mut namespace_count = 0;
    for statement in top_level {
        if let Node::StmtNamespace(namespace) = statement {
            namespace_count += 1;
            statements.extend(namespace.stmts.iter().flatten());
        }
    }
    if namespace_count > 1 {
        return None;
    }

    let mut collected = Declarations {
        functions: std::collections::HashMap::new(),
        classes: std::collections::HashMap::new(),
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

/// The single part of an unqualified name.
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
