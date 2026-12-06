//! Drops items from a comma-separated list, keeping the separators and
//! whitespace of what stays in place.

use std::collections::HashSet;

use php_parser::ast::{Arena, Node, Vec};
use php_parser::token::Token;

use super::nodeutil::{identifier_name, text};
use super::nodewalk::{comment_text, inspect, leading_token, set_leading_trivia};
use super::tokens::{self, whitespace_only};

/// Drops the items at the given indexes. A dropped first item hands its
/// leading whitespace to the item that takes its place, and an emptied list
/// loses the whitespace before its closing token, so `(\n    $a\n)` becomes
/// `()`.
pub fn remove_items<'a>(
    arena: &'a Arena,
    items: &mut Option<Vec<'a, Node<'a>>>,
    separators: &mut Option<Vec<'a, &'a Token<'a>>>,
    close_token: &mut Option<&'a Token<'a>>,
    drop: &[usize],
) {
    let Some(items) = items else {
        return;
    };
    let separator_list = separators.get_or_insert_with(|| Vec::new_in(arena));
    let has_trailing_separator = !items.is_empty() && separator_list.len() == items.len();

    let mut indexes = drop.to_vec();
    indexes.sort_unstable();
    indexes.dedup();
    for &index in indexes.iter().rev() {
        if index >= items.len() {
            continue;
        }
        if index == 0
            && items.len() > 1
            && let Some(own) = leading_token(&items[0])
            && leading_token(&items[1]).is_some()
        {
            set_leading_trivia(arena, &mut items[1], own.free_floating);
        }
        if index < items.len() - 1 || has_trailing_separator {
            separator_list.remove(index);
        } else if index > 0 {
            separator_list.remove(index - 1);
        }
        items.remove(index);
    }

    if items.is_empty() {
        separator_list.clear();
        if let Some(close) = close_token
            && whitespace_only(close.free_floating)
        {
            *close = tokens::with_trivia(arena, close, None);
        }
    }
}

/// Functions and constructs that read a method's arguments or local scope without naming the parameter.
const SCOPE_READERS: &[&str] = &[
    "func_get_args",
    "func_get_arg",
    "func_num_args",
    "get_defined_vars",
    "compact",
    "extract",
    "debug_backtrace",
];

/// The positions and names of the plain parameters the method body never names. A body that can read its scope
/// another way - `func_get_args()`, `compact()`, a variable variable, an include - reports none.
pub fn unused_params(method: &php_parser::ast::StmtClassMethod<'_>) -> (std::vec::Vec<usize>, HashSet<String>) {
    let mut indexes = std::vec::Vec::new();
    let mut names = HashSet::new();
    let Some(body @ Node::StmtStmtList(_)) = &method.stmt else {
        return (indexes, names);
    };
    let Some(used) = scope_usage(body) else {
        return (indexes, names);
    };
    for (index, parameter) in method.params.iter().flatten().enumerate() {
        let Node::Parameter(parameter_node) = parameter else {
            continue;
        };
        if parameter_node
            .modifiers
            .as_ref()
            .is_some_and(|modifiers| !modifiers.is_empty())
            || parameter_node.ampersand_tkn.is_some()
            || parameter_node.variadic_tkn.is_some()
        {
            continue;
        }
        let Some(Node::ExprVariable(variable)) = &parameter_node.var else {
            continue;
        };
        let Some(parameter_name) = identifier_name(variable.name.as_ref()) else {
            continue;
        };
        if used.contains(parameter_name) || !comment_text(parameter).is_empty() {
            continue;
        }
        indexes.push(index);
        names.insert(parameter_name.to_string());
    }
    (indexes, names)
}

/// The variable names the body uses, or none when it may read its scope without naming a variable.
fn scope_usage(body: &Node<'_>) -> Option<HashSet<String>> {
    let mut names = HashSet::new();
    let mut opaque = false;
    inspect(body, &mut |node| {
        match node {
            Node::ExprVariable(variable) => match identifier_name(variable.name.as_ref()) {
                Some(name) => {
                    names.insert(name.to_string());
                }
                None => opaque = true,
            },
            Node::ExprFunctionCall(call) => {
                let name = call.function.as_ref().and_then(last_name_part);
                if name.is_none_or(|name| SCOPE_READERS.contains(&name.to_lowercase().as_str())) {
                    opaque = true;
                }
            }
            Node::ExprInclude(_)
            | Node::ExprIncludeOnce(_)
            | Node::ExprRequire(_)
            | Node::ExprRequireOnce(_)
            | Node::ExprEval(_) => opaque = true,
            _ => {}
        }
        true
    });
    (!opaque).then_some(names)
}

/// The last part of a called function's name; none for a call through a variable or a closure.
fn last_name_part<'a>(node: &Node<'a>) -> Option<&'a str> {
    let parts = match node {
        Node::Name(name) => name.parts.as_deref(),
        Node::NameFullyQualified(name) => name.parts.as_deref(),
        Node::NameRelative(name) => name.parts.as_deref(),
        _ => None,
    }?;
    match parts.last()? {
        Node::NamePart(part) => Some(text(part.value)),
        _ => None,
    }
}

/// Whether a body may read a local variable without naming it: through `compact()`, `func_get_args()`, a variable
/// variable, a call through a variable, an include or eval.
pub fn reads_scope_indirectly(body: &Node<'_>) -> bool {
    scope_usage(body).is_none()
}
