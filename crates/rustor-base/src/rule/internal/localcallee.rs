//! Reads of the object a call is made on and of the method it reaches.

use php_parser::ast::{Node, StmtClass, StmtClassMethod, StmtFunction};

use super::nodeutil::{has_modifier_in, identifier_name, text};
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
    has_modifier_in(class.modifiers.as_deref(), "final")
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

/// Whether the method is declared static.
pub fn is_static(method: &StmtClassMethod<'_>) -> bool {
    super::nodeutil::has_modifier(method, "static")
}

/// The part of a method or function declaration that decides how a call
/// passes arguments to it.
pub struct Signature<'t, 'a> {
    pub returns_by_reference: bool,
    pub params: &'t [Node<'a>],
}

impl<'t, 'a> Signature<'t, 'a> {
    /// The signature of a class method.
    pub fn of_method(method: &'t StmtClassMethod<'a>) -> Self {
        Signature {
            returns_by_reference: method.ampersand_tkn.is_some(),
            params: method.params.as_deref().unwrap_or_default(),
        }
    }

    /// The signature of a function declaration.
    pub fn of_function(function: &'t StmtFunction<'a>) -> Self {
        Signature {
            returns_by_reference: function.ampersand_tkn.is_some(),
            params: function.params.as_deref().unwrap_or_default(),
        }
    }

    /// Whether the callee returns by reference or takes a parameter by
    /// reference, which a forwarding closure passes differently from a direct
    /// call.
    pub fn takes_by_reference(&self) -> bool {
        self.returns_by_reference
            || self
                .params
                .iter()
                .any(|parameter| !matches!(parameter, Node::Parameter(parameter) if parameter.ampersand_tkn.is_none()))
    }
}
