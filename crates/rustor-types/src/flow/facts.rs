//! What one function body says about its variables before the pass walks it: those something may retype
//! behind the statements' back.

use std::collections::{HashMap, HashSet};

use php_parser::ast::Node;
use php_parser::visitor::walk::walk;

use crate::funccall::single_name_part;
use crate::nodeutil::{identifier_name, node_id, text};
use crate::nodewalk::inspect;
use crate::variablescope::{has_hidden_access, has_hidden_access_in_scope};

#[derive(Default)]
pub struct Facts<'a> {
    /// Nothing is tracked: a variable-variable, `compact()`, an include, `goto` and alike.
    opaque: bool,
    /// Variables bound by reference, global, static, or assigned in a `finally`.
    untracked: HashSet<&'a str>,
    /// The uses by reference of the closures passed as an argument or as an item of an array argument, by address:
    /// PHPStan widens the variable by what the closure leaves it once it is created, and the pass does too. Calling
    /// a closure held in a variable widens it again, which the pass does not follow.
    passed_uses: HashSet<usize>,
    /// Every variable named, nested functions included.
    variables: HashSet<&'a str>,
    /// Properties bound by reference, by name.
    untracked_properties: HashSet<&'a str>,
    /// Properties written or narrowed in the body, which PHPStan types by the last write or check.
    narrowed_properties: HashSet<&'a str>,
    /// Static properties written or narrowed in the body, by name, with how often.
    narrowed_static_properties: HashMap<&'a str, usize>,
    /// How often the body calls each function or method. PHPStan narrows a repeated call by the checks of the first.
    calls: HashMap<String, usize>,
    /// How often it calls one only to assign the result in a statement, where nothing checks the call.
    assigned_calls: HashMap<String, usize>,
    /// The calls inside a condition, which may narrow a later one.
    checked_calls: HashSet<String>,
}

/// Whether the code may write its variables by a name the parser cannot see. An include of a nested function writes the
/// variables of that function, unless a closure takes some by reference.
fn may_retype_unseen(node: &Node<'_>) -> bool {
    let mut found = has_hidden_access_in_scope(node);
    inspect(node, &mut |node| {
        if let Node::ExprClosure(closure) = node {
            found |= closure
                .uses
                .iter()
                .flatten()
                .any(|used| matches!(used, Node::ExprClosureUse(used) if used.ampersand_tkn.is_some()))
                && has_hidden_access(node);
        }
        !found
    });
    found
}

impl<'a> Facts<'a> {
    pub fn collect<'t>(nodes: impl Iterator<Item = &'t Node<'a>>) -> Self
    where
        'a: 't,
    {
        let mut facts = Facts::default();
        for node in nodes {
            facts.opaque |= may_retype_unseen(node);
            walk(node, &mut |node| facts.read(node));
        }
        facts
    }

    /// The facts of the file scope. An include ahead of the first variable named, as of `vendor/autoload.php`, has
    /// nothing to retype yet.
    pub fn of_file(root: &Node<'a>) -> Self {
        let mut facts = Facts::default();
        facts.read_file(root);
        facts
    }

    fn read_file(&mut self, node: &Node<'a>) {
        let statements = match node {
            Node::Root(file) => file.stmts.as_deref(),
            Node::StmtNamespace(namespace) => namespace.stmts.as_deref(),
            _ => {
                walk(node, &mut |node| self.read(node));
                self.opaque |= !self.variables.is_empty() && may_retype_unseen(node);
                return;
            }
        };
        for statement in statements.unwrap_or_default() {
            self.read_file(statement);
        }
    }

    pub fn tracks(&self, variable: &str) -> bool {
        self.tracks_bound(variable)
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

    /// Whether the walked code writes or checks a static property of the name.
    pub fn narrows_static_property(&self, property: &str) -> bool {
        self.narrowed_static_properties.contains_key(property)
    }

    /// Whether the walked code writes or checks a static property of the name just once.
    pub fn narrows_static_property_once(&self, property: &str) -> bool {
        self.narrowed_static_properties.get(property) == Some(&1)
    }

    /// Whether a call is repeated and one of them may be checked.
    pub fn repeats_call(&self, name: &str) -> bool {
        let name = name.to_ascii_lowercase();
        let count = self.calls.get(&name).copied().unwrap_or_default();
        count > 1
            && count > self.assigned_calls.get(&name).copied().unwrap_or_default()
            && self.checked_calls.contains(&name)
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
            Node::Argument(argument) => {
                let values: Vec<&Node<'a>> = match &argument.expr {
                    Some(Node::ExprArray(array)) => array
                        .items
                        .iter()
                        .flatten()
                        .filter_map(|item| match item {
                            Node::ExprArrayItem(item) => item.val.as_ref(),
                            _ => None,
                        })
                        .collect(),
                    expr => expr.iter().collect(),
                };
                for value in values {
                    if let Node::ExprClosure(closure) = value {
                        self.passed_uses.extend(closure.uses.iter().flatten().map(node_id));
                    }
                }
            }
            Node::ExprClosureUse(used)
                if used.ampersand_tkn.is_some() && !self.passed_uses.contains(&node_id(node)) =>
            {
                self.untrack(used.var.as_ref());
            }
            Node::ExprArrayItem(item) if item.ampersand_tkn.is_some() => self.untrack(item.val.as_ref()),
            Node::StmtForeach(foreach) if foreach.ampersand_tkn.is_some() => {
                self.untrack(foreach.var.as_ref());
                self.untrack(foreach.expr.as_ref());
            }
            Node::StmtGlobal(global) => global.vars.iter().flatten().for_each(|var| self.untrack(Some(var))),
            Node::StmtStaticVar(variable) => self.untrack(variable.var.as_ref()),
            Node::StmtFinally(finally) => {
                for statement in finally.stmts.iter().flatten() {
                    walk(statement, &mut |node| {
                        if let Node::ExprAssign(assign) = node {
                            self.untrack(assign.var.as_ref());
                        }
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
        for condition in conditions(node) {
            walk(condition, &mut |node| {
                if let Some(name) = call_name(node) {
                    self.checked_calls.insert(name.to_ascii_lowercase());
                }
            });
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
            // a static property goes by `::name`
            Some(Node::ExprStaticPropertyFetch(fetch)) => {
                if let Some(Node::ExprVariable(variable)) = &fetch.prop
                    && let Some(name) = identifier_name(variable.name.as_ref())
                {
                    *self
                        .narrowed_static_properties
                        .entry(name.trim_start_matches('$'))
                        .or_default() += 1;
                }
            }
            Some(Node::ExprArrayDimFetch(fetch)) => self.write_property(fetch.var.as_ref()),
            Some(Node::ExprBrackets(brackets)) => self.write_property(brackets.expr.as_ref()),
            _ => {}
        }
    }
}

/// The expressions a node checks, whose calls PHPStan may narrow: the condition of a branch or loop, the operands
/// of a boolean operator, the conditions of a `match` and what `assert()` takes.
fn conditions<'t, 'a>(node: &'t Node<'a>) -> Vec<&'t Node<'a>> {
    match node {
        Node::StmtIf(node) => node.cond.iter().collect(),
        Node::StmtElseIf(node) => node.cond.iter().collect(),
        Node::StmtWhile(node) => node.cond.iter().collect(),
        Node::StmtDo(node) => node.cond.iter().collect(),
        Node::StmtFor(node) => node.cond.iter().flatten().collect(),
        Node::ExprTernary(node) => node.cond.iter().collect(),
        Node::ExprBooleanNot(node) => node.expr.iter().collect(),
        Node::ExprBinaryBooleanAnd(node) => node.left.iter().chain(&node.right).collect(),
        Node::ExprBinaryBooleanOr(node) => node.left.iter().chain(&node.right).collect(),
        Node::ExprBinaryLogicalAnd(node) => node.left.iter().chain(&node.right).collect(),
        Node::ExprBinaryLogicalOr(node) => node.left.iter().chain(&node.right).collect(),
        Node::ExprBinaryLogicalXor(node) => node.left.iter().chain(&node.right).collect(),
        Node::ExprMatch(node) => node.expr.iter().collect(),
        Node::MatchArm(arm) => arm.exprs.iter().flatten().collect(),
        Node::ExprFunctionCall(call)
            if single_name_part(call.function.as_ref())
                .is_some_and(|part| text(part.value).eq_ignore_ascii_case("assert")) =>
        {
            call.args.iter().flatten().collect()
        }
        _ => Vec::new(),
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
