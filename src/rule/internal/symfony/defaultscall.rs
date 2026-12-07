//! Adds a `$services->defaults()` call to a config closure.

use php_parser::ast::{Arena, ExprClosure, IntoNode, Node, StmtExpression};
use php_parser::token::TokenId;

use super::autowirednarrow::variable_name;
use crate::rule::internal::carboncall::method_call;
use crate::rule::internal::nodeutil;
use crate::rule::internal::nodewalk::{indentation, set_leading_trivia};
use crate::rule::internal::tokens;

/// Inserts `$services->defaults()->method_name();` right after the `$services = ...;` statement of the closure, as
/// rector-symfony's ServiceDefaultsCallClosureDecorator does. False when there is no such statement.
pub fn add_defaults_call<'a>(arena: &'a Arena, closure: &mut ExprClosure<'a>, method_name: &str) -> bool {
    let Some(statements) = closure.stmts.as_mut() else {
        return false;
    };
    let Some(index) = statements.iter().position(|statement| {
        matches!(statement, Node::StmtExpression(expression)
            if matches!(&expression.expr, Some(Node::ExprAssign(assign))
                if variable_name(assign.var.as_ref()) == Some("$services")))
    }) else {
        return false;
    };
    let mut services = php_parser::ast::ExprVariable {
        name: Some(nodeutil::identifier(arena, TokenId::T_VARIABLE, "$services")),
        ..Default::default()
    }
    .node(arena);
    let trivia = tokens::whitespace(arena, &format!("\n{}", indentation(&statements[index])));
    set_leading_trivia(arena, &mut services, trivia);
    let defaults = method_call(arena, services, "defaults", Vec::new());
    let added = StmtExpression {
        expr: Some(method_call(arena, defaults, method_name, Vec::new())),
        semi_colon_tkn: Some(tokens::char_token(arena, b';')),
        ..Default::default()
    }
    .node(arena);
    statements.insert(index + 1, added);
    true
}
