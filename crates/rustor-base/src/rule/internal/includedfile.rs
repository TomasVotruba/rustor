//! Finds a file included in a class body, which runs in the method's scope and
//! may use any private member, e.g. a template.

use php_parser::ast::Node;

use super::nodewalk;

/// Whether a statement of the class body, at any depth, outputs or returns an
/// included file. An assigned include, e.g. `$config = include 'config.php'`,
/// mostly returns data and does not count.
pub fn has_included_file(statements: &[Node<'_>]) -> bool {
    let mut found = false;
    for statement in statements {
        nodewalk::inspect(statement, &mut |node| {
            found |= match node {
                Node::StmtExpression(expression) => is_include(expression.expr.as_ref()),
                Node::StmtReturn(statement) => is_include(statement.expr.as_ref()),
                Node::StmtEcho(echo) => echo.exprs.iter().flatten().any(|expr| is_include(Some(expr))),
                _ => false,
            };
            !found
        });
        if found {
            return true;
        }
    }
    false
}

fn is_include(expr: Option<&Node<'_>>) -> bool {
    match expr {
        Some(Node::ExprBrackets(brackets)) => is_include(brackets.expr.as_ref()),
        Some(Node::ExprInclude(_) | Node::ExprIncludeOnce(_) | Node::ExprRequire(_) | Node::ExprRequireOnce(_)) => true,
        _ => false,
    }
}
