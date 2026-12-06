//! Finds the methods and functions whose declared return type can be narrowed
//! safely: no subclass can override them, so a tighter type cannot clash with an
//! override, and narrowing a return type never breaks a caller.

use php_parser::ast::{Node, StmtClass, StmtClassMethod};
use php_parser::token::Token;

use super::methodreturn::{always_terminates, collect_returns, contains_yield, last_always_terminates};
use super::nodeutil::{has_modifier, has_return_annotation, identifier_name};
use super::nodewalk::inspect;

/// The expressions of a function-like's own returns, none for a bare `return;`.
pub type Returns<'t, 'a> = [Option<&'t Node<'a>>];

/// Receives a method node, the method and its returns.
pub type NarrowMethod<'f, 't, 'a> = dyn FnMut(&'t Node<'a>, &'t StmtClassMethod<'a>, &Returns<'t, 'a>) + 'f;

/// Receives a function-like node, its return type, its returns and its body.
pub type NarrowFunction<'f, 't, 'a> =
    dyn FnMut(&'t Node<'a>, &'t Node<'a>, &Returns<'t, 'a>, Option<Body<'t, 'a>>) + 'f;

/// A function-like body to check for falling off the end.
#[derive(Clone, Copy)]
pub enum Body<'t, 'a> {
    /// A method body.
    Statement(&'t Node<'a>),
    /// The statements of a function or closure.
    Statements(&'t [Node<'a>]),
}

impl Body<'_, '_> {
    /// Whether every path returns, throws or exits.
    pub fn always_terminates(self) -> bool {
        match self {
            Body::Statement(statement) => always_terminates(statement),
            Body::Statements(statements) => last_always_terminates(Some(statements)),
        }
    }
}

/// Calls narrow for every typed class method a subclass cannot override - a
/// method of a final class, a final method, or a private one - with the method
/// node, the method and the expressions of its own returns. A method with an
/// `@return` docblock is offered too, so the caller must reconcile the tag with
/// the narrower type itself; a generator is skipped, as its declared type
/// describes the generator rather than its returns.
pub fn methods_with_return_docblock<'t, 'a>(root: &'t Node<'a>, narrow: &mut NarrowMethod<'_, 't, 'a>) {
    inspect(root, &mut |node| {
        let Node::StmtClass(class) = node else {
            return true;
        };
        // an anonymous class has no name and lives inside an expression, so leave it
        if class.name.is_none() {
            return true;
        }
        let final_class = has_class_modifier(class, "final");
        for statement in class.stmts.iter().flatten() {
            let Node::StmtClassMethod(method) = statement else {
                continue;
            };
            let Some(body) = &method.stmt else {
                continue;
            };
            if method.return_type.is_none() {
                continue;
            }
            if !final_class && !has_modifier(method, "final") && !has_modifier(method, "private") {
                continue;
            }
            if contains_yield(body) {
                continue;
            }
            let returns: Vec<Option<&Node<'_>>> = collect_returns(body)
                .into_iter()
                .map(|return_node| return_node.expr.as_ref())
                .collect();
            if returns.is_empty() {
                continue;
            }
            narrow(statement, method, &returns);
        }
        true
    });
}

fn has_class_modifier(class: &StmtClass<'_>, name: &str) -> bool {
    class
        .modifiers
        .iter()
        .flatten()
        .any(|modifier| identifier_name(Some(modifier)).is_some_and(|value| value.eq_ignore_ascii_case(name)))
}

/// Calls narrow for every typed function, closure and arrow function - none
/// can be overridden - with the function node, its return type, the
/// expressions of its own returns, and the body to check for falling off the
/// end (none for an arrow function, whose expression is its single return). A
/// function with an `@return` docblock is skipped, since a narrower native type
/// would contradict it, as is a generator.
pub fn functions<'t, 'a>(root: &'t Node<'a>, narrow: &mut NarrowFunction<'_, 't, 'a>) {
    inspect(root, &mut |node| {
        match node {
            Node::StmtFunction(function) => narrow_body(
                node,
                function.return_type.as_ref(),
                function.function_tkn,
                function.attr_groups.as_deref(),
                function.stmts.as_deref().unwrap_or_default(),
                narrow,
            ),
            Node::ExprClosure(function) => narrow_body(
                node,
                function.return_type.as_ref(),
                function.static_tkn.or(function.function_tkn),
                function.attr_groups.as_deref(),
                function.stmts.as_deref().unwrap_or_default(),
                narrow,
            ),
            Node::ExprArrowFunction(function) => {
                if let Some(return_type) = &function.return_type
                    && !function.expr.as_ref().is_some_and(contains_yield)
                    && !has_return_docblock(function.static_tkn.or(function.fn_tkn), function.attr_groups.as_deref())
                {
                    narrow(node, return_type, &[function.expr.as_ref()], None);
                }
            }
            _ => {}
        }
        true
    });
}

fn narrow_body<'t, 'a>(
    node: &'t Node<'a>,
    return_type: Option<&'t Node<'a>>,
    function_token: Option<&Token<'_>>,
    attribute_groups: Option<&[Node<'_>]>,
    statements: &'t [Node<'a>],
    narrow: &mut NarrowFunction<'_, 't, 'a>,
) {
    let Some(return_type) = return_type else {
        return;
    };
    if has_return_docblock(function_token, attribute_groups) || statements.iter().any(contains_yield) {
        return;
    }
    let returns: Vec<Option<&Node<'_>>> = statements
        .iter()
        .flat_map(collect_returns)
        .map(|return_node| return_node.expr.as_ref())
        .collect();
    if returns.is_empty() {
        return;
    }
    narrow(node, return_type, &returns, Some(Body::Statements(statements)));
}

/// Whether the docblock before a function's leading token - its first
/// attribute group, else `static` or the `function`/`fn` keyword - carries an
/// `@return` tag.
fn has_return_docblock(function_token: Option<&Token<'_>>, attribute_groups: Option<&[Node<'_>]>) -> bool {
    if let Some(Node::AttributeGroup(group)) = attribute_groups.and_then(<[Node<'_>]>::first) {
        return has_return_annotation(group.open_attribute_tkn);
    }
    has_return_annotation(function_token)
}
