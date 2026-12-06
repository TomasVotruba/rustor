//! Reads the variables of function-like bodies a return rule inspects.

use php_parser::ast::Node;

use super::nodeutil::identifier_name;

/// The name of a plain variable, `$` included.
pub fn variable_name<'a>(node: &Node<'a>) -> Option<&'a str> {
    let Node::ExprVariable(variable) = node else {
        return None;
    };
    identifier_name(variable.name.as_ref())
}

/// Hands every statement list of each function-like body in root to rewrite,
/// with the variables whose dropped write could be observed, unless blocked
/// picks a node of that body. Code outside a function writes globals, so it is
/// never touched; a by-reference return or a hidden variable access leaves the
/// whole body alone.
pub fn rewrite<'a>(
    root: &mut php_parser::ast::Node<'a>,
    rewrite_list: &mut dyn FnMut(&mut php_parser::ast::Vec<'a, Node<'a>>, &std::collections::HashSet<String>),
    blocked: &dyn Fn(&Node<'_>) -> bool,
) {
    super::nodewalk::inspect_mut(root, &mut |node| {
        let skipped = match &*node {
            Node::StmtClassMethod(method) => {
                method.ampersand_tkn.is_some()
                    || !matches!(method.stmt, Some(Node::StmtStmtList(_)))
                    || method.stmt.as_ref().is_some_and(|body| skips(body, blocked))
            }
            Node::StmtFunction(function) => function.ampersand_tkn.is_some() || skips(node, blocked),
            Node::ExprClosure(closure) => closure.ampersand_tkn.is_some() || skips(node, blocked),
            _ => return true,
        };
        if skipped {
            return true;
        }
        let unsafe_names = match &*node {
            Node::StmtClassMethod(method) => match &method.stmt {
                Some(body) => unsafe_variables(method.params.as_deref(), None, body),
                None => return true,
            },
            Node::StmtFunction(function) => unsafe_variables(function.params.as_deref(), None, node),
            Node::ExprClosure(closure) => unsafe_variables(closure.params.as_deref(), closure.uses.as_deref(), node),
            _ => return true,
        };
        let statements = match node {
            Node::StmtClassMethod(method) => match &mut method.stmt {
                Some(Node::StmtStmtList(body)) => &mut body.stmts,
                _ => return true,
            },
            Node::StmtFunction(function) => &mut function.stmts,
            Node::ExprClosure(closure) => &mut closure.stmts,
            _ => return true,
        };
        if let Some(statements) = statements {
            rewrite_tree(statements, &unsafe_names, rewrite_list);
        }
        true
    });
}

fn skips(body: &Node<'_>, blocked: &dyn Fn(&Node<'_>) -> bool) -> bool {
    if super::variablescope::has_hidden_access(body) {
        return true;
    }
    let mut found = false;
    super::nodewalk::inspect(body, &mut |node| {
        if blocked(node) {
            found = true;
        }
        !found
    });
    found
}

/// Rewrites one statement list, then every block nested in it within the same
/// scope; nested function-likes are reached on their own.
fn rewrite_tree<'a>(
    statements: &mut php_parser::ast::Vec<'a, Node<'a>>,
    unsafe_names: &std::collections::HashSet<String>,
    rewrite_list: &mut dyn FnMut(&mut php_parser::ast::Vec<'a, Node<'a>>, &std::collections::HashSet<String>),
) {
    rewrite_list(statements, unsafe_names);
    for statement in statements.iter_mut() {
        rewrite_nested(statement, unsafe_names, rewrite_list);
    }
}

fn rewrite_nested<'a>(
    statement: &mut Node<'a>,
    unsafe_names: &std::collections::HashSet<String>,
    rewrite_list: &mut dyn FnMut(&mut php_parser::ast::Vec<'a, Node<'a>>, &std::collections::HashSet<String>),
) {
    let nested = |node: Option<&mut Node<'a>>, rewrite_list: &mut dyn FnMut(&mut _, &_)| {
        if let Some(node) = node {
            rewrite_nested(node, unsafe_names, rewrite_list);
        }
    };
    match statement {
        Node::StmtStmtList(node) => rewrite_list_of(&mut node.stmts, unsafe_names, rewrite_list),
        Node::StmtIf(node) => {
            nested(node.stmt.as_mut(), rewrite_list);
            for else_if in node.else_if.iter_mut().flatten() {
                nested(Some(else_if), rewrite_list);
            }
            nested(node.r#else.as_mut(), rewrite_list);
        }
        Node::StmtElseIf(node) => nested(node.stmt.as_mut(), rewrite_list),
        Node::StmtElse(node) => nested(node.stmt.as_mut(), rewrite_list),
        Node::StmtFor(node) => nested(node.stmt.as_mut(), rewrite_list),
        Node::StmtForeach(node) => nested(node.stmt.as_mut(), rewrite_list),
        Node::StmtWhile(node) => nested(node.stmt.as_mut(), rewrite_list),
        Node::StmtDo(node) => nested(node.stmt.as_mut(), rewrite_list),
        Node::StmtSwitch(node) => {
            for case in node.cases.iter_mut().flatten() {
                nested(Some(case), rewrite_list);
            }
        }
        Node::StmtCase(node) => rewrite_list_of(&mut node.stmts, unsafe_names, rewrite_list),
        Node::StmtDefault(node) => rewrite_list_of(&mut node.stmts, unsafe_names, rewrite_list),
        Node::StmtTry(node) => {
            rewrite_list_of(&mut node.stmts, unsafe_names, rewrite_list);
            for catch in node.catches.iter_mut().flatten() {
                nested(Some(catch), rewrite_list);
            }
            nested(node.finally.as_mut(), rewrite_list);
        }
        Node::StmtCatch(node) => rewrite_list_of(&mut node.stmts, unsafe_names, rewrite_list),
        Node::StmtFinally(node) => rewrite_list_of(&mut node.stmts, unsafe_names, rewrite_list),
        _ => {}
    }
}

fn rewrite_list_of<'a>(
    statements: &mut Option<php_parser::ast::Vec<'a, Node<'a>>>,
    unsafe_names: &std::collections::HashSet<String>,
    rewrite_list: &mut dyn FnMut(&mut php_parser::ast::Vec<'a, Node<'a>>, &std::collections::HashSet<String>),
) {
    if let Some(statements) = statements {
        rewrite_tree(statements, unsafe_names, rewrite_list);
    }
}

/// The variables bound to storage outside the local slot, whose last write a
/// caller, a closure or an array can still observe: a by-reference parameter
/// or closure use, a global, a static, and either side of a reference
/// assignment, foreach or destructuring anywhere in the body.
fn unsafe_variables(
    params: Option<&[Node<'_>]>,
    uses: Option<&[Node<'_>]>,
    body: &Node<'_>,
) -> std::collections::HashSet<String> {
    let mut names = std::collections::HashSet::new();
    let mut mark = |node: Option<&Node<'_>>| {
        if let Some(name) = node.and_then(variable_name) {
            names.insert(name.to_string());
        }
    };
    for param in params.unwrap_or_default() {
        if let Node::Parameter(parameter) = param
            && parameter.ampersand_tkn.is_some()
        {
            mark(parameter.var.as_ref());
        }
    }
    for closure_use in uses.unwrap_or_default() {
        if let Node::ExprClosureUse(closure_use) = closure_use
            && closure_use.ampersand_tkn.is_some()
        {
            mark(closure_use.var.as_ref());
        }
    }
    super::nodewalk::inspect(body, &mut |node| {
        match node {
            Node::StmtGlobal(global) => global.vars.iter().flatten().for_each(|variable| mark(Some(variable))),
            Node::StmtStaticVar(static_var) => mark(static_var.var.as_ref()),
            Node::ExprAssignReference(assign) => {
                mark(assign.var.as_ref());
                mark(assign.expr.as_ref());
            }
            Node::ExprClosureUse(closure_use) if closure_use.ampersand_tkn.is_some() => mark(closure_use.var.as_ref()),
            Node::StmtForeach(foreach) if foreach.ampersand_tkn.is_some() => mark(foreach.var.as_ref()),
            Node::ExprArrayItem(item) if item.ampersand_tkn.is_some() => mark(item.val.as_ref()),
            _ => {}
        }
        true
    });
    names
}
