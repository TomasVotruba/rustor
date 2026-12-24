//! Walks a tree telling each node which class-like body it sits in, so a rule
//! can check that `self` or `static` resolves to the class it expects.

use php_parser::ast::{Arena, Identifier, IntoNode, Name, NamePart, Node, StmtClass, Vec};
use php_parser::token::TokenId;
use php_parser::visitor::walk::for_each_child;
use php_parser::visitor::walk_mut::for_each_child_mut;

use super::nodeutil::{has_modifier_in, identifier};
pub use super::scope::Kind;
use super::tokens::{self, Trivia};

/// Where a node sits. C is what the walk tells about the enclosing class.
#[derive(Debug, Clone, Copy)]
pub struct Scope<C> {
    pub kind: Kind,
    /// The enclosing class when kind is [`Kind::Class`].
    pub class: Option<C>,
    /// Set inside a closure or arrow function, whose scope and `$this` can be
    /// rebound at runtime.
    pub in_closure: bool,
}

impl<C> Scope<C> {
    fn of(kind: Kind) -> Self {
        Scope {
            kind,
            class: None,
            in_closure: false,
        }
    }
}

/// Calls visit for every node under root with the scope it sits in,
/// descending only while visit returns true. A class body opens a new scope,
/// the arguments of an anonymous class are evaluated in the scope around it,
/// and a named function leaves every class scope behind.
pub fn walk<'t, 'a>(root: &'t Node<'a>, visit: &mut dyn FnMut(&'t Node<'a>, &Scope<&'t StmtClass<'a>>) -> bool) {
    walk_node(root, &Scope::of(Kind::None), visit);
}

fn walk_node<'t, 'a>(
    node: &'t Node<'a>,
    scope: &Scope<&'t StmtClass<'a>>,
    visit: &mut dyn FnMut(&'t Node<'a>, &Scope<&'t StmtClass<'a>>) -> bool,
) {
    if !visit(node, scope) {
        return;
    }
    let body = match node {
        Node::StmtClass(class) => {
            for argument in class.args.iter().flatten() {
                walk_node(argument, scope, visit);
            }
            let class_scope = Scope {
                kind: Kind::Class,
                class: Some(&**class),
                in_closure: false,
            };
            for statement in class.stmts.iter().flatten() {
                walk_node(statement, &class_scope, visit);
            }
            return;
        }
        Node::StmtTrait(typed) => (&typed.stmts, Kind::Trait),
        Node::StmtInterface(typed) => (&typed.stmts, Kind::Interface),
        Node::StmtEnum(typed) => (&typed.stmts, Kind::Enum),
        Node::StmtFunction(typed) => (&typed.stmts, Kind::None),
        Node::ExprClosure(_) | Node::ExprArrowFunction(_) if !scope.in_closure => {
            let inner = Scope {
                in_closure: true,
                ..*scope
            };
            for_each_child(node, &mut |child| walk_node(child, &inner, visit));
            return;
        }
        _ => {
            for_each_child(node, &mut |child| walk_node(child, scope, visit));
            return;
        }
    };
    let (statements, kind) = body;
    let inner = Scope::of(kind);
    for statement in statements.iter().flatten() {
        walk_node(statement, &inner, visit);
    }
}

/// Like [`walk`], with nodes the visit may change. Entering a class, the walk
/// asks describe what to tell about it, as the class itself stays borrowed.
pub fn walk_mut<'a, C: Clone>(
    root: &mut Node<'a>,
    describe: &dyn Fn(&StmtClass<'a>) -> C,
    visit: &mut dyn FnMut(&mut Node<'a>, &Scope<C>) -> bool,
) {
    walk_node_mut(root, &Scope::of(Kind::None), describe, visit);
}

fn walk_node_mut<'a, C: Clone>(
    node: &mut Node<'a>,
    scope: &Scope<C>,
    describe: &dyn Fn(&StmtClass<'a>) -> C,
    visit: &mut dyn FnMut(&mut Node<'a>, &Scope<C>) -> bool,
) {
    if !visit(node, scope) {
        return;
    }
    let (statements, kind) = match node {
        Node::StmtClass(class) => {
            for argument in class.args.iter_mut().flatten() {
                walk_node_mut(argument, scope, describe, visit);
            }
            let class_scope = Scope {
                kind: Kind::Class,
                class: Some(describe(class)),
                in_closure: false,
            };
            for statement in class.stmts.iter_mut().flatten() {
                walk_node_mut(statement, &class_scope, describe, visit);
            }
            return;
        }
        Node::StmtTrait(typed) => (&mut typed.stmts, Kind::Trait),
        Node::StmtInterface(typed) => (&mut typed.stmts, Kind::Interface),
        Node::StmtEnum(typed) => (&mut typed.stmts, Kind::Enum),
        Node::StmtFunction(typed) => (&mut typed.stmts, Kind::None),
        Node::ExprClosure(_) | Node::ExprArrowFunction(_) if !scope.in_closure => {
            let inner = Scope {
                in_closure: true,
                ..scope.clone()
            };
            for_each_child_mut(node, &mut |child| walk_node_mut(child, &inner, describe, visit));
            return;
        }
        _ => {
            for_each_child_mut(node, &mut |child| walk_node_mut(child, scope, describe, visit));
            return;
        }
    };
    let inner = Scope::of(kind);
    for statement in statements.iter_mut().flatten() {
        walk_node_mut(statement, &inner, describe, visit);
    }
}

/// Whether a class is declared final.
pub fn has_final_modifier(class: &StmtClass<'_>) -> bool {
    has_modifier_in(class.modifiers.as_deref(), "final")
}

/// Whether the class is declared `abstract`.
pub fn has_abstract_modifier(class: &StmtClass<'_>) -> bool {
    has_modifier_in(class.modifiers.as_deref(), "abstract")
}

/// Turns `class Foo` into `final class Foo`, moving the leading whitespace of
/// the first keyword onto the new modifier.
pub fn prepend_final<'a>(arena: &'a Arena, class: &mut StmtClass<'a>) {
    let mut final_token = tokens::token(arena, TokenId::T_FINAL, "final");
    let leading = match class.modifiers.as_mut().and_then(|modifiers| modifiers.first_mut()) {
        Some(Node::Identifier(identifier)) => identifier.identifier_tkn.as_mut(),
        _ => class.class_tkn.as_mut(),
    };
    if let Some(leading) = leading {
        final_token = tokens::with_trivia(arena, final_token, leading.free_floating);
        *leading = tokens::with_trivia(arena, leading, tokens::whitespace(arena, " "));
    }
    let mut modifiers = Vec::new_in(arena);
    modifiers.push(
        Identifier {
            identifier_tkn: Some(final_token),
            value: final_token.value,
            ..Default::default()
        }
        .node(arena),
    );
    modifiers.extend(class.modifiers.take().into_iter().flatten());
    class.modifiers = Some(modifiers);
}

/// Builds the `self` or `static` class reference, its token carrying the
/// trivia.
pub fn keyword<'a>(arena: &'a Arena, keyword: &str, trivia: Trivia<'a>) -> Node<'a> {
    if keyword == "static" {
        let mut node = identifier(arena, TokenId::T_STATIC, keyword);
        if let Node::Identifier(static_keyword) = &mut node
            && let Some(token) = static_keyword.identifier_tkn
        {
            static_keyword.identifier_tkn = Some(tokens::with_trivia(arena, token, trivia));
        }
        return node;
    }
    let token = tokens::with_trivia(arena, tokens::token(arena, TokenId::T_STRING, keyword), trivia);
    let mut parts = Vec::new_in(arena);
    parts.push(
        NamePart {
            string_tkn: Some(token),
            value: token.value,
            ..Default::default()
        }
        .node(arena),
    );
    Name {
        parts: Some(parts),
        ..Default::default()
    }
    .node(arena)
}

/// Whether nothing can extend a class: one declared final, or an anonymous
/// class.
pub fn is_final_or_anonymous(class: &StmtClass<'_>) -> bool {
    class.name.is_none() || has_final_modifier(class)
}

/// Builds `self::class` or `static::class`, taking over the leading trivia of
/// the node it replaces.
pub fn class_const_fetch<'a>(arena: &'a Arena, keyword_name: &str, replaced: &Node<'a>) -> Node<'a> {
    let trivia = php_parser::visitor::leading::leading_token(replaced).and_then(|leading| leading.free_floating);
    php_parser::ast::ExprClassConstFetch {
        class: Some(keyword(arena, keyword_name, trivia)),
        double_colon_tkn: Some(tokens::token(arena, TokenId::T_PAAMAYIM_NEKUDOTAYIM, "::")),
        r#const: Some(identifier(arena, TokenId::T_CLASS, "class")),
        ..Default::default()
    }
    .node(arena)
}

/// Whether a token has a comment among its trivia.
pub fn carries_comment(carrier: Option<&php_parser::token::Token<'_>>) -> bool {
    carrier
        .and_then(|carrier| carrier.free_floating)
        .unwrap_or_default()
        .iter()
        .any(|trivia| trivia.id != TokenId::T_WHITESPACE)
}
