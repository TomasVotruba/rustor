//! What one function body says about its variables before the pass walks it: those something may retype
//! behind the statements' back.

use std::collections::{HashMap, HashSet};

use php_parser::ast::Node;
use php_parser::visitor::walk::walk;

use crate::funccall::single_name_part;
use crate::nodeutil::{identifier_name, text};
use crate::variablescope::has_hidden_access;

#[derive(Default)]
pub struct Facts<'a> {
    /// Nothing is tracked: a variable-variable, `compact()`, an include, `goto` and alike.
    opaque: bool,
    /// Variables bound by reference, global, static, or assigned in a `finally`.
    untracked: HashSet<&'a str>,
    /// Variables read in a `finally`, which may run from anywhere in its `try`.
    in_finally: HashSet<&'a str>,
    /// Every variable named, nested functions included.
    variables: HashSet<&'a str>,
    /// Properties bound by reference, by name.
    untracked_properties: HashSet<&'a str>,
    /// Properties written or narrowed in the body, which PHPStan types by the last write or check.
    narrowed_properties: HashSet<&'a str>,
    /// How often the body calls each function or method. PHPStan narrows a repeated call by the checks of the first.
    calls: HashMap<String, usize>,
    /// How often it calls one only to assign the result in a statement, where nothing checks the call.
    assigned_calls: HashMap<String, usize>,
}

impl<'a> Facts<'a> {
    pub fn collect<'t>(nodes: impl Iterator<Item = &'t Node<'a>>) -> Self
    where
        'a: 't,
    {
        let mut facts = Facts::default();
        for node in nodes {
            facts.opaque |= has_hidden_access(node);
            walk(node, &mut |node| facts.read(node));
        }
        facts
    }

    pub fn tracks(&self, variable: &str) -> bool {
        self.tracks_bound(variable) && !self.in_finally.contains(variable)
    }

    /// Whether what is written to a variable bounds what it holds.
    pub fn tracks_bound(&self, variable: &str) -> bool {
        !self.opaque && !self.untracked.contains(variable)
    }

    /// The variables named here that start out undefined, without the bound ones, `$this` and superglobals.
    pub fn undefined<'f>(&'f self, bound: &'f Facts<'a>) -> impl Iterator<Item = &'a str> + use<'a, 'f> {
        self.variables
            .difference(&bound.variables)
            .copied()
            .filter(|name| !name.starts_with("$_") && !matches!(*name, "$this" | "$GLOBALS"))
    }

    pub fn tracks_property(&self, object: &str, property: &str) -> bool {
        self.tracks(object) && !self.untracked_properties.contains(property)
    }

    pub fn narrows_property(&self, property: &str) -> bool {
        self.narrowed_properties.contains(property)
    }

    /// Whether a call is repeated and one of them may be checked.
    pub fn repeats_call(&self, name: &str) -> bool {
        let name = name.to_ascii_lowercase();
        let count = self.calls.get(&name).copied().unwrap_or_default();
        count > 1 && count > self.assigned_calls.get(&name).copied().unwrap_or_default()
    }

    fn read(&mut self, node: &Node<'a>) {
        match node {
            Node::StmtGoto(_) => self.opaque = true,
            Node::ExprVariable(variable) => self.variables.extend(identifier_name(variable.name.as_ref())),
            Node::ExprAssignReference(assign) => {
                self.untrack(assign.var.as_ref());
                self.untrack(assign.expr.as_ref());
                self.write_property(assign.var.as_ref());
            }
            Node::ExprClosureUse(used) if used.ampersand_tkn.is_some() => self.untrack(used.var.as_ref()),
            Node::ExprArrayItem(item) if item.ampersand_tkn.is_some() => self.untrack(item.val.as_ref()),
            Node::StmtForeach(foreach) if foreach.ampersand_tkn.is_some() => {
                self.untrack(foreach.var.as_ref());
                self.untrack(foreach.expr.as_ref());
            }
            Node::StmtGlobal(global) => global.vars.iter().flatten().for_each(|var| self.untrack(Some(var))),
            Node::StmtStaticVar(variable) => self.untrack(variable.var.as_ref()),
            Node::StmtFinally(finally) => {
                for statement in finally.stmts.iter().flatten() {
                    walk(statement, &mut |node| match node {
                        Node::ExprVariable(variable) => {
                            self.in_finally.extend(identifier_name(variable.name.as_ref()));
                        }
                        Node::ExprAssign(assign) => self.untrack(assign.var.as_ref()),
                        _ => {}
                    });
                }
            }
            Node::StmtExpression(statement) => {
                if let Some(Node::ExprAssign(assign)) = &statement.expr
                    && let Some(call) = &assign.expr
                    && let Some(name) = call_name(call)
                {
                    *self.assigned_calls.entry(name.to_ascii_lowercase()).or_default() += 1;
                }
            }
            Node::ExprAssign(assign) => self.write_property(assign.var.as_ref()),
            Node::ExprAssignCoalesce(assign) => self.write_property(assign.var.as_ref()),
            Node::ExprInstanceOf(check) => self.write_property(check.expr.as_ref()),
            Node::ExprFunctionCall(_)
            | Node::ExprMethodCall(_)
            | Node::ExprNullsafeMethodCall(_)
            | Node::ExprStaticCall(_) => {
                if let Some(name) = call_name(node) {
                    *self.calls.entry(name.to_ascii_lowercase()).or_default() += 1;
                }
            }
            _ => {}
        }
    }

    /// Stops tracking the variable an expression writes to, `$items` for `$items['key']`.
    fn untrack(&mut self, target: Option<&Node<'a>>) {
        match target {
            Some(Node::ExprVariable(variable)) => {
                self.untracked.extend(identifier_name(variable.name.as_ref()));
            }
            Some(Node::ExprPropertyFetch(fetch)) => {
                self.untracked_properties.extend(identifier_name(fetch.prop.as_ref()));
            }
            Some(Node::ExprArrayDimFetch(fetch)) => self.untrack(fetch.var.as_ref()),
            _ => {}
        }
    }

    fn write_property(&mut self, target: Option<&Node<'a>>) {
        match target {
            Some(Node::ExprPropertyFetch(fetch)) => {
                self.narrowed_properties.extend(identifier_name(fetch.prop.as_ref()));
            }
            Some(Node::ExprArrayDimFetch(fetch)) => self.write_property(fetch.var.as_ref()),
            Some(Node::ExprBrackets(brackets)) => self.write_property(brackets.expr.as_ref()),
            _ => {}
        }
    }
}

/// The name a call is counted by: the function, or the method whatever its object.
fn call_name<'a>(node: &Node<'a>) -> Option<&'a str> {
    match node {
        Node::ExprFunctionCall(call) => single_name_part(call.function.as_ref()).map(|part| text(part.value)),
        Node::ExprMethodCall(call) => Some(identifier_name(call.method.as_ref()).unwrap_or_default()),
        Node::ExprNullsafeMethodCall(call) => Some(identifier_name(call.method.as_ref()).unwrap_or_default()),
        Node::ExprStaticCall(call) => Some(identifier_name(call.call.as_ref()).unwrap_or_default()),
        _ => None,
    }
}
