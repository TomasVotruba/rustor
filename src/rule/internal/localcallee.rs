//! Reads of the object a call is made on and of the method it reaches.

use php_parser::ast::{Node, StmtClass, StmtClassMethod};

use super::nodeutil::{identifier_name, text};
use super::nodewalk::inspect;

/// Whether the node is the `$this` variable.
pub fn is_this(node: Option<&Node<'_>>) -> bool {
    match node {
        Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()) == Some("$this"),
        _ => false,
    }
}

/// The method the class itself declares under the name, which PHP matches
/// without regard to case.
pub fn method<'t, 'a>(class: &'t StmtClass<'a>, name: &str) -> Option<&'t StmtClassMethod<'a>> {
    class.stmts.iter().flatten().find_map(|statement| match statement {
        Node::StmtClassMethod(method)
            if identifier_name(method.name.as_ref()).is_some_and(|own| own.eq_ignore_ascii_case(name)) =>
        {
            Some(&**method)
        }
        _ => None,
    })
}

/// Whether the file declares strict_types=1.
pub fn strict_types(root: &Node<'_>) -> bool {
    let mut found = false;
    inspect(root, &mut |node| {
        let Node::StmtConstant(constant) = node else {
            return !found;
        };
        if identifier_name(constant.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("strict_types"))
            && let Some(Node::ScalarLnumber(number)) = &constant.expr
            && text(number.value) == "1"
        {
            found = true;
        }
        false
    });
    found
}

/// Whether no subclass can override the method: it is private or final, or
/// its class is final.
pub fn sealed(class: &StmtClass<'_>, method: &StmtClassMethod<'_>) -> bool {
    if super::nodeutil::has_modifier(method, "private") || super::nodeutil::has_modifier(method, "final") {
        return true;
    }
    class.modifiers.iter().flatten().any(|modifier| {
        matches!(modifier, Node::Identifier(identifier) if text(identifier.value).eq_ignore_ascii_case("final"))
    })
}

/// Calls visit for every named or anonymous class of the tree, with its node.
pub fn each_class<'t, 'a>(root: &'t Node<'a>, visit: &mut dyn FnMut(&'t Node<'a>, &'t StmtClass<'a>)) {
    inspect(root, &mut |node| {
        if let Node::StmtClass(class) = node {
            visit(node, class);
        }
        true
    });
}
