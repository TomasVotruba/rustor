//! Lists the variables a closure wrapping some code must import.

use std::collections::HashSet;

use php_parser::ast::Node;

use crate::rule::internal::nodeutil::identifier_name;
use crate::rule::internal::nodewalk::inspect;

/// Superglobals are reachable in every scope, so a closure never imports them.
const SUPERGLOBALS: [&str; 9] = [
    "$GLOBALS",
    "$_SERVER",
    "$_GET",
    "$_POST",
    "$_FILES",
    "$_COOKIE",
    "$_SESSION",
    "$_REQUEST",
    "$_ENV",
];

/// Lists, in order of first appearance, the variables the nodes read from the
/// scope around them, which a closure wrapping them must import with `use`:
/// neither `$this`, a superglobal, one of the excluded names, nor a variable
/// first assigned inside. A nested closure contributes its own `use` list, a
/// nested arrow function what its body reads beyond its parameters.
pub fn use_variables(nodes: &[&Node<'_>], excluded: &HashSet<String>) -> Vec<String> {
    let mut collector = Collector {
        seen: excluded.clone(),
        names: Vec::new(),
    };
    for node in nodes {
        collector.visit(node);
    }
    collector.names
}

struct Collector {
    seen: HashSet<String>,
    names: Vec<String>,
}

impl Collector {
    fn visit(&mut self, node: &Node<'_>) {
        inspect(node, &mut |child| match child {
            Node::ExprClosure(closure) => {
                for closure_use in closure.uses.iter().flatten() {
                    self.visit(closure_use);
                }
                false
            }
            Node::ExprArrowFunction(arrow) => {
                let mut inner = self.seen.clone();
                for parameter in arrow.params.iter().flatten() {
                    if let Node::Parameter(parameter) = parameter
                        && let Some(name) = variable_name(parameter.var.as_ref())
                    {
                        inner.insert(name.to_string());
                    }
                }
                let body: Vec<&Node<'_>> = arrow.expr.iter().collect();
                for name in use_variables(&body, &inner) {
                    self.seen.insert(name.clone());
                    self.names.push(name);
                }
                false
            }
            Node::StmtClass(_) | Node::StmtFunction(_) => false,
            Node::ExprAssign(assign) => {
                if let Some(expr) = &assign.expr {
                    self.visit(expr);
                }
                match variable_name(assign.var.as_ref()) {
                    Some(name) => {
                        self.seen.insert(name.to_string());
                    }
                    None => {
                        if let Some(var) = &assign.var {
                            self.visit(var);
                        }
                    }
                }
                false
            }
            Node::ExprVariable(_) => {
                if let Some(name) = variable_name(Some(child))
                    && !self.seen.contains(name)
                    && name != "$this"
                    && !SUPERGLOBALS.contains(&name)
                {
                    self.seen.insert(name.to_string());
                    self.names.push(name.to_string());
                }
                true
            }
            _ => true,
        });
    }
}

fn variable_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    match node {
        Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()),
        _ => None,
    }
}
