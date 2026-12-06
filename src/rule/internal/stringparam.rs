//! Tells whether an expression is certainly a string by its syntax: a string literal, or a variable holding
//! a `string`-typed parameter of its function that is never reassigned and cannot be null.

use php_parser::ast::{Node, Parameter};
use php_parser::position::Position;
use php_parser::typescope::{self, Scopes};

use super::funccall::{is_constant, single_name_part};
use super::nodeutil::{identifier_name, text};
use super::nodewalk::inspect;

/// Answers [`Checker::is_string`] for the expressions of one file.
pub struct Checker<'t, 'a> {
    scopes: Scopes<'t, 'a>,
    functions: Vec<Function<'t, 'a>>,
}

struct Function<'t, 'a> {
    position: Option<Position>,
    params: &'t [Node<'a>],
}

impl<'t, 'a> Checker<'t, 'a> {
    /// Gathers the function scopes of a file.
    pub fn new(root: &'t Node<'a>) -> Self {
        let mut functions = Vec::new();
        inspect(root, &mut |node| {
            let params = match node {
                Node::StmtFunction(function) => &function.params,
                Node::StmtClassMethod(function) => &function.params,
                Node::ExprClosure(function) => &function.params,
                Node::ExprArrowFunction(function) => &function.params,
                _ => return true,
            };
            functions.push(Function {
                position: node.position(),
                params: params.as_deref().unwrap_or_default(),
            });
            true
        });
        Checker {
            scopes: typescope::collect(root),
            functions,
        }
    }

    /// Whether an expression is certainly a string.
    pub fn is_string(&self, expr: &Node<'_>) -> bool {
        match expr {
            Node::ScalarString(_) => true,
            Node::ExprVariable(variable) => {
                let Some(Node::Identifier(identifier)) = &variable.name else {
                    return false;
                };
                let Some(position) = variable.position else {
                    return false;
                };
                if !self
                    .parameter(text(identifier.value), &position)
                    .is_some_and(is_non_null_string)
                {
                    return false;
                }
                // a reassigned parameter has more than one definition and resolves to nothing
                self.scopes.resolve_value(expr, Some(&position)).as_deref() == Some("string")
            }
            _ => false,
        }
    }

    /// The parameter of the innermost function around a position that declares the named variable.
    fn parameter(&self, name: &str, variable_position: &Position) -> Option<&'t Parameter<'a>> {
        let mut innermost: Option<(&Function<'t, 'a>, &Position)> = None;
        for candidate in &self.functions {
            let Some(position) = &candidate.position else {
                continue;
            };
            if position.start_pos > variable_position.start_pos || position.end_pos < variable_position.end_pos {
                continue;
            }
            if innermost.is_none_or(|(_, innermost_position)| width(position) < width(innermost_position)) {
                innermost = Some((candidate, position));
            }
        }
        let (innermost, _) = innermost?;

        innermost.params.iter().find_map(|param| {
            let Node::Parameter(param) = param else {
                return None;
            };
            let Some(Node::ExprVariable(variable)) = &param.var else {
                return None;
            };
            (identifier_name(variable.name.as_ref()) == Some(name)).then_some(&**param)
        })
    }
}

fn is_non_null_string(param: &Parameter<'_>) -> bool {
    if !param.r#type.as_ref().is_some_and(is_string_type) {
        return false;
    }
    if param.variadic_tkn.is_some() || param.ampersand_tkn.is_some() {
        return false;
    }
    param
        .default_value
        .as_ref()
        .is_none_or(|default| !is_constant(default, "null"))
}

/// Whether a declared type is `string`, which parses as an identifier or a one-part name.
fn is_string_type(type_node: &Node<'_>) -> bool {
    match type_node {
        Node::Identifier(identifier) => text(identifier.value).eq_ignore_ascii_case("string"),
        Node::Name(_) => {
            single_name_part(Some(type_node)).is_some_and(|part| text(part.value).eq_ignore_ascii_case("string"))
        }
        _ => false,
    }
}

fn width(span: &Position) -> i32 {
    span.end_pos - span.start_pos
}
