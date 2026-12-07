//! Reads the expressions a statement evaluates itself.

use php_parser::ast::Node;

/// The expressions a statement evaluates itself, not counting those of the
/// statements nested in it, as Rector's ExprInTopStmtMatcher reads them.
pub fn top_expressions<'t, 'a>(statement: &'t Node<'a>) -> Vec<&'t Node<'a>> {
    match statement {
        Node::StmtExpression(typed) => typed.expr.iter().collect(),
        Node::StmtReturn(typed) => typed.expr.iter().collect(),
        Node::StmtEcho(typed) => typed.exprs.iter().flatten().collect(),
        Node::StmtIf(typed) => {
            let mut expressions: Vec<&Node<'a>> = typed.cond.iter().collect();
            for else_if in typed.else_if.iter().flatten() {
                if let Node::StmtElseIf(else_if) = else_if {
                    expressions.extend(else_if.cond.iter());
                }
            }
            expressions
        }
        Node::StmtWhile(typed) => typed.cond.iter().collect(),
        Node::StmtDo(typed) => typed.cond.iter().collect(),
        Node::StmtSwitch(typed) => typed.cond.iter().collect(),
        Node::StmtForeach(typed) => typed
            .expr
            .iter()
            .chain(typed.key.iter())
            .chain(typed.var.iter())
            .collect(),
        Node::StmtFor(typed) => typed
            .init
            .iter()
            .flatten()
            .chain(typed.cond.iter().flatten())
            .chain(typed.r#loop.iter().flatten())
            .collect(),
        _ => Vec::new(),
    }
}

/// Like [`top_expressions`], with expressions to change.
pub fn top_expressions_mut<'t, 'a>(statement: &'t mut Node<'a>) -> Vec<&'t mut Node<'a>> {
    match statement {
        Node::StmtExpression(typed) => typed.expr.iter_mut().collect(),
        Node::StmtReturn(typed) => typed.expr.iter_mut().collect(),
        Node::StmtEcho(typed) => typed.exprs.iter_mut().flatten().collect(),
        Node::StmtIf(typed) => {
            let mut expressions: Vec<&mut Node<'a>> = typed.cond.iter_mut().collect();
            for else_if in typed.else_if.iter_mut().flatten() {
                if let Node::StmtElseIf(else_if) = else_if {
                    expressions.extend(else_if.cond.iter_mut());
                }
            }
            expressions
        }
        Node::StmtWhile(typed) => typed.cond.iter_mut().collect(),
        Node::StmtDo(typed) => typed.cond.iter_mut().collect(),
        Node::StmtSwitch(typed) => typed.cond.iter_mut().collect(),
        Node::StmtForeach(typed) => typed
            .expr
            .iter_mut()
            .chain(typed.key.iter_mut())
            .chain(typed.var.iter_mut())
            .collect(),
        Node::StmtFor(typed) => typed
            .init
            .iter_mut()
            .flatten()
            .chain(typed.cond.iter_mut().flatten())
            .chain(typed.r#loop.iter_mut().flatten())
            .collect(),
        _ => Vec::new(),
    }
}
