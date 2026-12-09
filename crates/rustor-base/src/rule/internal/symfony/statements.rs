//! Reaches statement lists and adds statements to a method body.

use php_parser::ast::{Arena, Node, StmtClassMethod, Vec};

use super::constructorinjection::indentation_of_method;
use super::parse::parse_statement;
use crate::rule::internal::nodewalk::{set_leading_trivia, token_comments};
use crate::rule::internal::tokens;

/// The statement list a node holds directly, Rector's StmtsAware nodes: a block, a function or closure body, a
/// namespace, a case.
pub fn statements<'t, 'a>(node: &'t Node<'a>) -> Option<&'t Option<Vec<'a, Node<'a>>>> {
    Some(match node {
        Node::Root(typed) => &typed.stmts,
        Node::StmtStmtList(typed) => &typed.stmts,
        Node::StmtFunction(typed) => &typed.stmts,
        Node::ExprClosure(typed) => &typed.stmts,
        Node::StmtNamespace(typed) => &typed.stmts,
        Node::StmtCase(typed) => &typed.stmts,
        Node::StmtDefault(typed) => &typed.stmts,
        _ => return None,
    })
}

/// Like [`statements`], with a list the caller may change.
pub fn statements_mut<'t, 'a>(node: &'t mut Node<'a>) -> Option<&'t mut Option<Vec<'a, Node<'a>>>> {
    Some(match node {
        Node::Root(typed) => &mut typed.stmts,
        Node::StmtStmtList(typed) => &mut typed.stmts,
        Node::StmtFunction(typed) => &mut typed.stmts,
        Node::ExprClosure(typed) => &mut typed.stmts,
        Node::StmtNamespace(typed) => &mut typed.stmts,
        Node::StmtCase(typed) => &mut typed.stmts,
        Node::StmtDefault(typed) => &mut typed.stmts,
        _ => return None,
    })
}

/// Adds a statement at the end of a method body, one level in from the method. A comment before the closing brace
/// would end up below the new statement, so that body is declined.
pub fn append_statement<'a>(arena: &'a Arena, method: &mut StmtClassMethod<'a>, code: &str) -> bool {
    let indent = indentation_of_method(method);
    let Some(Node::StmtStmtList(body)) = method.stmt.as_mut() else {
        return false;
    };
    if !token_comments(body.close_curly_bracket_tkn).is_empty() {
        return false;
    }
    let Some(mut statement) = parse_statement(arena, code) else {
        return false;
    };
    if php_parser::visitor::leading::leading_token(&statement).is_none() {
        return false;
    }
    set_leading_trivia(
        arena,
        &mut statement,
        tokens::whitespace(arena, &format!("\n{indent}    ")),
    );
    body.stmts.get_or_insert_with(|| Vec::new_in(arena)).push(statement);
    true
}
