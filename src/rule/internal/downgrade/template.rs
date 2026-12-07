//! Builds nodes from PHP code with placeholders for existing nodes.

use std::collections::HashMap;

use php_parser::ast::{Arena, Node, Vec};

use crate::rule::internal::nodeutil::identifier_name;
use crate::rule::internal::nodewalk::{clone, inspect, leading_token, replace, set_leading_trivia};
use crate::rule::internal::snippet::{parse_expression, parse_statements};

/// Parses PHP expression code and swaps each `$__name` placeholder for
/// nodes[name], which takes over the placeholder's leading whitespace. A node
/// used by several placeholders is copied for all but the last.
pub fn expression<'a>(arena: &'a Arena, code: &str, nodes: HashMap<&str, Node<'a>>) -> Option<Node<'a>> {
    let expression = parse_expression(arena, code)?;
    let mut filler = Filler::new(nodes, &[&expression]);
    Some(filler.fill(arena, expression))
}

/// Parses PHP statement code, written with its leading line breaks and
/// indentation, and fills its placeholders as [`expression`] does.
pub fn statements<'a>(arena: &'a Arena, code: &str, nodes: HashMap<&str, Node<'a>>) -> Option<Vec<'a, Node<'a>>> {
    let mut statements = parse_statements(arena, code)?;
    let roots: std::vec::Vec<&Node<'a>> = statements.iter().collect();
    let mut filler = Filler::new(nodes, &roots);
    let parsed = std::mem::replace(&mut statements, Vec::new_in(arena));
    for statement in parsed {
        statements.push(filler.fill(arena, statement));
    }
    Some(statements)
}

struct Filler<'n, 'a> {
    nodes: HashMap<&'n str, Node<'a>>,
    /// How many placeholders still wait for each node.
    remaining: HashMap<String, usize>,
}

impl<'n, 'a> Filler<'n, 'a> {
    fn new(nodes: HashMap<&'n str, Node<'a>>, roots: &[&Node<'a>]) -> Self {
        let mut remaining = HashMap::new();
        for root in roots {
            inspect(root, &mut |node| {
                if let Some(name) = placeholder(node) {
                    *remaining.entry(name.to_string()).or_insert(0) += 1;
                }
                true
            });
        }
        Filler { nodes, remaining }
    }

    fn fill(&mut self, arena: &'a Arena, mut root: Node<'a>) -> Node<'a> {
        if let Some(replacement) = self.replacement(arena, &root) {
            return replacement;
        }
        replace(&mut root, &mut |node| self.replacement(arena, node));
        root
    }

    fn replacement(&mut self, arena: &'a Arena, node: &Node<'a>) -> Option<Node<'a>> {
        let name = placeholder(node)?;
        let remaining = self.remaining.get_mut(name)?;
        *remaining = remaining.saturating_sub(1);
        let mut replacement = if *remaining == 0 {
            self.nodes.remove(name)?
        } else {
            clone(arena, self.nodes.get(name)?)
        };
        if leading_token(&replacement).is_some()
            && let Some(placeholder_leading) = leading_token(node)
        {
            set_leading_trivia(arena, &mut replacement, placeholder_leading.free_floating);
        }
        Some(replacement)
    }
}

/// The name of a `$__name` placeholder.
fn placeholder<'a>(node: &Node<'a>) -> Option<&'a str> {
    let Node::ExprVariable(variable) = node else {
        return None;
    };
    identifier_name(variable.name.as_ref())?.strip_prefix("$__")
}
