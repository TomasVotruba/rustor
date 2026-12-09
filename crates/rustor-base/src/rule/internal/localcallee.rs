//! Reads of the object a call is made on and of the method it reaches.

use php_parser::ast::{Node, StmtClass, StmtClassMethod, StmtFunction};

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

/// Parameter types whose argument checks depend on the strict_types mode of
/// the calling site.
const SCALAR_TYPES: &[&str] = &["int", "float", "string", "bool", "false", "true"];

/// Functions reading the arguments as passed, extra ones included.
const ARGUMENT_FUNCTIONS: &[&str] = &["func_get_args", "func_get_arg", "func_num_args"];

/// Whether the method is declared static.
pub fn is_static(method: &StmtClassMethod<'_>) -> bool {
    super::nodeutil::has_modifier(method, "static")
}

/// The part of a method or function declaration that decides how a call
/// passes arguments to it.
pub struct Signature<'t, 'a> {
    pub returns_by_reference: bool,
    pub params: &'t [Node<'a>],
    pub body: &'t [Node<'a>],
}

impl<'t, 'a> Signature<'t, 'a> {
    /// The signature of a class method.
    pub fn of_method(method: &'t StmtClassMethod<'a>) -> Self {
        Signature {
            returns_by_reference: method.ampersand_tkn.is_some(),
            params: method.params.as_deref().unwrap_or_default(),
            body: method.stmt.as_slice(),
        }
    }

    /// The signature of a function declaration.
    pub fn of_function(function: &'t StmtFunction<'a>) -> Self {
        Signature {
            returns_by_reference: function.ampersand_tkn.is_some(),
            params: function.params.as_deref().unwrap_or_default(),
            body: function.stmts.as_deref().unwrap_or_default(),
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

    /// Whether a parameter type mentions a scalar, whose argument check follows
    /// the strict_types mode of the calling site.
    pub fn has_scalar_typed_parameter(&self) -> bool {
        self.params.iter().any(|parameter| match parameter {
            Node::Parameter(parameter) => parameter.r#type.as_ref().is_some_and(mentions_scalar),
            _ => true,
        })
    }

    /// Whether the body calls func_get_args() or a sibling, which would see
    /// the extra arguments a forwarding closure drops.
    pub fn reads_arguments(&self) -> bool {
        let mut found = false;
        for statement in self.body {
            inspect(statement, &mut |node| {
                if let Node::ExprFunctionCall(call) = node
                    && last_name_part(call.function.as_ref())
                        .is_some_and(|name| ARGUMENT_FUNCTIONS.contains(&name.to_lowercase().as_str()))
                {
                    found = true;
                }
                !found
            });
        }
        found
    }
}

fn mentions_scalar(type_node: &Node<'_>) -> bool {
    let mut found = false;
    inspect(type_node, &mut |node| {
        let value = match node {
            Node::Identifier(identifier) => Some(identifier.value),
            Node::NamePart(part) => Some(part.value),
            _ => None,
        };
        if let Some(value) = value {
            found = found || SCALAR_TYPES.contains(&text(value).to_lowercase().as_str());
        }
        !found
    });
    found
}

fn last_name_part<'a>(function: Option<&Node<'a>>) -> Option<&'a str> {
    let parts = match function? {
        Node::Name(name) => name.parts.as_deref(),
        Node::NameFullyQualified(name) => name.parts.as_deref(),
        _ => None,
    }?;
    match parts.last()? {
        Node::NamePart(part) => Some(text(part.value)),
        _ => None,
    }
}
