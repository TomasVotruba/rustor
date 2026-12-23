//! Where a node sits: its class-like and its function.

use php_parser::ast::Node;
use php_parser::visitor::nsresolver::resolved_name;
use php_parser::visitor::walk::for_each_child;

/// The class-like declaration a body belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Kind {
    #[default]
    None,
    Class,
    Trait,
    Interface,
    Enum,
}

/// Where a node sits.
#[derive(Clone, Default)]
pub struct Scope<'t, 'a> {
    pub kind: Kind,
    /// The enclosing class-like declaration, an anonymous class included.
    pub class_like: Option<&'t Node<'a>>,
    /// The fully qualified name of class_like, or a synthetic one for an anonymous class.
    pub class_name: String,
    /// The fully qualified name class_like extends, empty when none.
    pub parent_name: String,
    /// The nearest enclosing method, function or closure; none in top-level code.
    /// An arrow function shares the scope around it.
    pub function: Option<&'t Node<'a>>,
}

/// Calls visit for every node under root with the scope it sits in. A class-like
/// node is visited with its own scope.
pub fn walk<'t, 'a>(root: &'t Node<'a>, visit: &mut dyn FnMut(&'t Node<'a>, &Scope<'t, 'a>)) {
    walk_node(root, &Scope::default(), visit);
}

fn walk_node<'t, 'a>(node: &'t Node<'a>, scope: &Scope<'t, 'a>, visit: &mut dyn FnMut(&'t Node<'a>, &Scope<'t, 'a>)) {
    let statements = match node {
        Node::StmtClass(class) => {
            let inner = class_like_scope(node);
            visit(node, &inner);
            for argument in class.args.iter().flatten() {
                walk_node(argument, scope, visit);
            }
            for statement in class.stmts.iter().flatten() {
                walk_node(statement, &inner, visit);
            }
            return;
        }
        Node::StmtTrait(typed) => &typed.stmts,
        Node::StmtInterface(typed) => &typed.stmts,
        Node::StmtEnum(typed) => &typed.stmts,
        Node::StmtFunction(_) => {
            visit(node, scope);
            let inner = Scope {
                function: Some(node),
                ..Scope::default()
            };
            for_each_child(node, &mut |child| walk_node(child, &inner, visit));
            return;
        }
        Node::StmtClassMethod(_) | Node::ExprClosure(_) => {
            visit(node, scope);
            let inner = Scope {
                function: Some(node),
                ..scope.clone()
            };
            for_each_child(node, &mut |child| walk_node(child, &inner, visit));
            return;
        }
        _ => {
            visit(node, scope);
            for_each_child(node, &mut |child| walk_node(child, scope, visit));
            return;
        }
    };
    let inner = class_like_scope(node);
    visit(node, &inner);
    for statement in statements.iter().flatten() {
        walk_node(statement, &inner, visit);
    }
}

fn class_like_scope<'t, 'a>(node: &'t Node<'a>) -> Scope<'t, 'a> {
    let mut scope = Scope {
        class_like: Some(node),
        class_name: class_like_name(node),
        ..Scope::default()
    };
    scope.kind = match node {
        Node::StmtClass(class) => {
            if let Some(extends) = &class.extends {
                scope.parent_name = normalize(resolved_name(extends).unwrap_or_default()).to_string();
            }
            Kind::Class
        }
        Node::StmtTrait(_) => Kind::Trait,
        Node::StmtInterface(_) => Kind::Interface,
        Node::StmtEnum(_) => Kind::Enum,
        _ => Kind::None,
    };
    scope
}

/// The declaration's fully qualified name, or for an anonymous class `AnonymousClass` and an id unique to the node, as
/// PHPStan names it `AnonymousClass` and a hash.
pub fn class_like_name(node: &Node<'_>) -> String {
    match resolved_name(node) {
        Some(name) => normalize(name).to_string(),
        None => format!("{ANONYMOUS_CLASS}{:p}", node.attributes()),
    }
}

const ANONYMOUS_CLASS: &str = "AnonymousClass";

/// Whether a class name is one [`class_like_name`] gives an anonymous class, a leading backslash allowed.
pub fn is_anonymous_class(name: &str) -> bool {
    normalize(name)
        .strip_prefix(ANONYMOUS_CLASS)
        .is_some_and(|id| id.starts_with("0x"))
}

/// A class name without its leading backslash.
pub fn normalize(name: &str) -> &str {
    name.strip_prefix('\\').unwrap_or(name)
}
