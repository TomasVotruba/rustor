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
