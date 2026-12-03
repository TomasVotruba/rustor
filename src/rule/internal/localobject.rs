//! Proves, without type inference, that a method call's receiver is a local
//! variable holding an instance of a known class: a parameter declared with
//! that class, or a variable assigned `new ThatClass(...)` before the call,
//! which the body then never touches except to call or fetch on it.

use php_parser::ast::{ExprMethodCall, Node, Parameter};
use php_parser::visitor::nsresolver::resolved_name;

use super::nodeutil::identifier_name;
use super::nodewalk::inspect;
use super::variablescope::{count_variable, has_hidden_access};

/// Calls visit for every method call made directly in a function, method or
/// closure body, its receiver proven to hold one of the classes, given
/// lowercase and fully qualified without the leading backslash. Calls in
/// top-level code and arrow functions are not visited.
pub fn calls<'t, 'a>(root: &'t Node<'a>, classes: &[&str], visit: &mut dyn FnMut(&'t ExprMethodCall<'a>)) {
    inspect(root, &mut |node| {
        match node {
            Node::StmtFunction(function) => {
                visit_body(function.params.as_deref(), function.stmts.as_deref(), classes, visit)
            }
            Node::StmtClassMethod(method) => {
                if let Some(Node::StmtStmtList(body)) = &method.stmt {
                    visit_body(method.params.as_deref(), body.stmts.as_deref(), classes, visit);
                }
            }
            Node::ExprClosure(closure) => {
                visit_body(closure.params.as_deref(), closure.stmts.as_deref(), classes, visit)
            }
            _ => {}
        }
        true
    });
}

fn visit_body<'t, 'a>(
    params: Option<&'t [Node<'a>]>,
    statements: Option<&'t [Node<'a>]>,
    classes: &[&str],
    visit: &mut dyn FnMut(&'t ExprMethodCall<'a>),
) {
    let statements = statements.unwrap_or_default();
    if statements.iter().any(has_hidden_access) {
        return;
    }
    let checker = Checker {
        classes,
        params: params.unwrap_or_default(),
        statements,
    };
    for call in own_method_calls(statements) {
        if checker.holds_class(call) {
            visit(call);
        }
    }
}

/// Whether a node opens a scope of its own.
fn is_nested_scope(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::StmtFunction(_) | Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtClass(_)
    )
}

/// The method calls of a body, leaving out those of nested functions,
/// closures and classes.
fn own_method_calls<'t, 'a>(statements: &'t [Node<'a>]) -> Vec<&'t ExprMethodCall<'a>> {
    let mut found = Vec::new();
    for statement in statements {
        inspect(statement, &mut |node| {
            if is_nested_scope(node) {
                return false;
            }
            if let Node::ExprMethodCall(call) = node {
                found.push(&**call);
            }
            true
        });
    }
    found
}

struct Checker<'c, 't, 'a> {
    classes: &'c [&'c str],
    params: &'t [Node<'a>],
    statements: &'t [Node<'a>],
}

impl<'t, 'a> Checker<'_, 't, 'a> {
    fn holds_class(&self, call: &ExprMethodCall<'a>) -> bool {
        let Some(Node::ExprVariable(variable)) = &call.var else {
            return false;
        };
        let Some(name) = identifier_name(variable.name.as_ref()) else {
            return false;
        };
        if name == "$this" {
            return false;
        }

        if let Some(parameter) = self.parameter(name) {
            if parameter.default_value.is_some()
                || parameter.ampersand_tkn.is_some()
                || parameter.variadic_tkn.is_some()
                || !self.is_class(parameter.r#type.as_ref())
            {
                return false;
            }
        } else if !self.assigned_before(name, call) {
            return false;
        }
        self.only_member_access(name)
    }

    fn parameter(&self, name: &str) -> Option<&'t Parameter<'a>> {
        self.params.iter().find_map(|parameter| match parameter {
            Node::Parameter(parameter) if is_variable_named(parameter.var.as_ref(), name) => Some(&**parameter),
            _ => None,
        })
    }

    /// Whether a top-level statement of the body written before the call
    /// assigns the variable a `new` of one of the classes.
    fn assigned_before(&self, name: &str, call: &ExprMethodCall<'a>) -> bool {
        for statement in self.statements {
            if contains(statement, call) {
                return false;
            }
            if let Node::StmtExpression(expression) = statement
                && let Some(Node::ExprAssign(assign)) = &expression.expr
                && is_variable_named(assign.var.as_ref(), name)
                && self.is_new(assign.expr.as_ref())
            {
                return true;
            }
        }
        false
    }

    /// Whether every mention of the variable in the body is an assignment of
    /// a `new` of one of the classes or a method call or property fetch on
    /// it. Mentions inside nested functions and closures are not safe.
    fn only_member_access(&self, name: &str) -> bool {
        let mut safe_mentions = 0;
        for statement in self.statements {
            inspect(statement, &mut |node| {
                if is_nested_scope(node) {
                    return false;
                }
                let safe = match node {
                    Node::ExprAssign(assign) => {
                        is_variable_named(assign.var.as_ref(), name) && self.is_new(assign.expr.as_ref())
                    }
                    Node::ExprMethodCall(call) => is_variable_named(call.var.as_ref(), name),
                    Node::ExprNullsafeMethodCall(call) => is_variable_named(call.var.as_ref(), name),
                    Node::ExprPropertyFetch(fetch) => is_variable_named(fetch.var.as_ref(), name),
                    Node::ExprNullsafePropertyFetch(fetch) => is_variable_named(fetch.var.as_ref(), name),
                    _ => false,
                };
                if safe {
                    safe_mentions += 1;
                }
                true
            });
        }
        let mentions: usize = self
            .statements
            .iter()
            .map(|statement| count_variable(statement, name))
            .sum();
        safe_mentions == mentions
    }

    fn is_new(&self, expr: Option<&Node<'_>>) -> bool {
        matches!(expr, Some(Node::ExprNew(new)) if self.is_class(new.class.as_ref()))
    }

    /// Whether a name node resolves to one of the classes.
    fn is_class(&self, name: Option<&Node<'_>>) -> bool {
        let Some(name @ (Node::Name(_) | Node::NameFullyQualified(_))) = name else {
            return false;
        };
        let Some(resolved) = resolved_name(name) else {
            return false;
        };
        let resolved = resolved.strip_prefix('\\').unwrap_or(resolved).to_lowercase();
        self.classes.contains(&resolved.as_str())
    }
}

fn is_variable_named(node: Option<&Node<'_>>, name: &str) -> bool {
    matches!(node, Some(Node::ExprVariable(variable)) if identifier_name(variable.name.as_ref()) == Some(name))
}

/// Whether a statement is or encloses the call.
fn contains<'a>(statement: &Node<'a>, call: &ExprMethodCall<'a>) -> bool {
    let mut found = false;
    inspect(statement, &mut |node| {
        if let Node::ExprMethodCall(own) = node
            && std::ptr::eq::<ExprMethodCall<'a>>(&**own, call)
        {
            found = true;
        }
        !found
    });
    found
}
