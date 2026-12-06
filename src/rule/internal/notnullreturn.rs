//! Matches the `if (X !== null) { return X; }` guard and the `return null;` that tends to follow it, shared
//! by the rules folding them.

use std::collections::HashSet;

use php_parser::ast::{Node, StmtIf, StmtReturn};

use super::funccall::is_constant;
use super::nodewalk::{comment_text, inspect, token_comments, token_text};
use super::sideeffect;

/// Matches an `if` without else or elseif whose condition is `X !== null` or `null !== X` and whose body is
/// only `return X;`, returning the if and that return. X must be free of side effects, since folding drops
/// one evaluation.
pub fn match_guard<'t, 'a>(statement: &'t Node<'a>) -> Option<(&'t StmtIf<'a>, &'t StmtReturn<'a>)> {
    let Node::StmtIf(if_stmt) = statement else {
        return None;
    };
    if if_stmt.if_tkn.is_none()
        || if_stmt.colon_tkn.is_some()
        || if_stmt.else_if.as_deref().is_some_and(|else_ifs| !else_ifs.is_empty())
        || if_stmt.r#else.is_some()
    {
        return None;
    }
    let Some(Node::ExprBinaryNotIdentical(not_identical)) = &if_stmt.cond else {
        return None;
    };
    let (left, right) = (not_identical.left.as_ref()?, not_identical.right.as_ref()?);
    let compared = if is_constant(left, "null") {
        right
    } else if is_constant(right, "null") {
        left
    } else {
        return None;
    };
    if !sideeffect::free(compared) {
        return None;
    }

    let guarded = only_return(if_stmt.stmt.as_ref()?)?;
    let returned = guarded.expr.as_ref()?;
    if guarded.return_tkn.is_none() || token_text(returned) != token_text(compared) {
        return None;
    }
    Some((if_stmt, guarded))
}

/// Whether a statement is `return null;`, in any casing.
pub fn is_return_null(statement: &Node<'_>) -> bool {
    matches!(statement, Node::StmtReturn(return_stmt)
        if return_stmt.return_tkn.is_some() && return_stmt.expr.as_ref().is_some_and(|expr| is_constant(expr, "null")))
}

/// Whether an `if` statement carries a comment anywhere but in the leading trivia of its `if` keyword.
pub fn has_inner_comment(statement: &Node<'_>) -> bool {
    let Node::StmtIf(if_stmt) = statement else {
        return false;
    };
    // the `if` keyword is the first token of the statement
    comment_text(statement).len() > token_comments(if_stmt.if_tkn).len()
}

/// The single return statement an `if` body consists of, braced or not.
fn only_return<'t, 'a>(body: &'t Node<'a>) -> Option<&'t StmtReturn<'a>> {
    let body = match body {
        Node::StmtStmtList(list) => match list.stmts.as_deref() {
            Some([single]) => single,
            _ => return None,
        },
        _ => body,
    };
    match body {
        Node::StmtReturn(return_stmt) => Some(return_stmt),
        _ => None,
    }
}

/// The key [`by_reference_ifs`] holds an `if` by.
pub fn address(if_stmt: &StmtIf<'_>) -> usize {
    std::ptr::from_ref(if_stmt) as usize
}

/// Collects, by [`address`], the ifs inside functions returning by reference: such a function returns `$x`
/// as a reference, which a folded return may not.
pub fn by_reference_ifs(root: &Node<'_>) -> HashSet<usize> {
    let mut statements = HashSet::new();
    inspect(root, &mut |node| {
        let ampersand = match node {
            Node::StmtFunction(function) => function.ampersand_tkn,
            Node::StmtClassMethod(function) => function.ampersand_tkn,
            Node::ExprClosure(function) => function.ampersand_tkn,
            _ => None,
        };
        if ampersand.is_none() {
            return true;
        }
        inspect(node, &mut |inner| {
            if let Node::StmtIf(if_stmt) = inner {
                statements.insert(address(if_stmt));
            }
            true
        });
        false
    });
    statements
}
