//! Drops items from a comma-separated list, keeping the separators and
//! whitespace of what stays in place.

use std::collections::HashSet;

use php_parser::ast::{Arena, Node, StmtClassMethod, Vec};
use php_parser::token::Token;

use super::blankline;
use super::docblock;
use super::doctrine::last_name_part;
use super::nodeutil::identifier_name;
use super::nodewalk::{comment_text, inspect, leading_token, set_leading_trivia, token_comments};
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

/// Whether a comment follows the item at the index, before the next item or
/// the closing token.
pub fn has_comment_after(
    items: &[Node<'_>],
    separators: Option<&[&Token<'_>]>,
    close: Option<&Token<'_>>,
    index: usize,
) -> bool {
    let separator = separators.and_then(|separators| separators.get(index)).copied();
    let next = match items.get(index + 1) {
        Some(item) => leading_token(item),
        None => close,
    };
    !token_comments(separator).is_empty() || !token_comments(next).is_empty()
}

/// Whether the `@param` tags of the named parameters (each with its leading
/// `$`) can go line by line: none may carry continuation lines, such as the
/// rows of a multi-line array shape.
pub fn can_remove_param_tags(method: &StmtClassMethod<'_>, names: &HashSet<String>) -> bool {
    let Some((_, comment)) = docblock::doc_comment(docblock::method_leading_token(method)) else {
        return true;
    };
    let lines: std::vec::Vec<&str> = comment.split('\n').collect();
    for (index, line) in lines.iter().enumerate() {
        let Some(param) = docblock::parse_param_line(line) else {
            continue;
        };
        if !names.contains(&param.name) || index + 1 >= lines.len() {
            continue;
        }
        let next = lines[index + 1].trim();
        let next = next.strip_prefix('*').unwrap_or(next).trim();
        if !next.is_empty() && next != "/" && !next.starts_with('@') {
            return false;
        }
    }
    true
}

/// Drops the `@param` lines of the named parameters from the method docblock,
/// and the docblock itself once nothing else is left in it.
pub fn remove_param_tags<'a>(arena: &'a Arena, method: &mut StmtClassMethod<'a>, names: &HashSet<String>) {
    let Some((doc_index, comment)) = docblock::doc_comment(docblock::method_leading_token(method)) else {
        return;
    };
    let lines: std::vec::Vec<&str> = comment.split('\n').collect();
    let kept: std::vec::Vec<&str> = lines
        .iter()
        .copied()
        .filter(|line| docblock::parse_param_line(line).is_none_or(|param| !names.contains(&param.name)))
        .collect();
    if kept.len() == lines.len() {
        return;
    }
    let value = docblock::tidy(&kept.join("\n"));
    if let Some(carrier) = docblock::method_leading_token_mut(method) {
        docblock::update(arena, carrier, doc_index, &value);
    }
}

/// Drops the parameters at the given indexes from a method. When none stays,
/// Rector prints the method afresh, one body statement a line, so the blank
/// lines of its body go too.
pub fn remove_params<'a>(arena: &'a Arena, method: &mut StmtClassMethod<'a>, drop: &[usize]) {
    remove_items(
        arena,
        &mut method.params,
        &mut method.separator_tkns,
        &mut method.close_parenthesis_tkn,
        drop,
    );
    if method.params.as_ref().is_some_and(|params| !params.is_empty()) {
        return;
    }
    if let Some(Node::StmtStmtList(body)) = method.stmt.as_mut() {
        let statements = body.stmts.as_deref_mut().unwrap_or(&mut []);
        blankline::collapse(arena, statements, &mut body.close_curly_bracket_tkn);
    }
}

/// Functions that read a method's arguments or local scope without naming the
/// parameter.
const SCOPE_READERS: &[&str] = &[
    "func_get_args",
    "func_get_arg",
    "func_num_args",
    "get_defined_vars",
    "compact",
    "extract",
    "debug_backtrace",
];

/// The positions and names of the plain parameters the method body never
/// names. A body that can read its scope another way - `func_get_args()`,
/// `compact()`, a variable variable, an include - reports none.
pub fn unused_params(method: &StmtClassMethod<'_>) -> (std::vec::Vec<usize>, HashSet<String>) {
    let mut indexes = std::vec::Vec::new();
    let mut names = HashSet::new();
    let Some(body @ Node::StmtStmtList(_)) = method.stmt.as_ref() else {
        return (indexes, names);
    };
    let Some(used) = scope_usage(body) else {
        return (indexes, names);
    };
    for (index, param) in method.params.iter().flatten().enumerate() {
        let Node::Parameter(parameter) = param else {
            continue;
        };
        if parameter
            .modifiers
            .as_ref()
            .is_some_and(|modifiers| !modifiers.is_empty())
            || parameter.ampersand_tkn.is_some()
            || parameter.variadic_tkn.is_some()
        {
            continue;
        }
        let Some(Node::ExprVariable(variable)) = parameter.var.as_ref() else {
            continue;
        };
        let Some(name) = identifier_name(variable.name.as_ref()) else {
            continue;
        };
        if used.contains(name) || !comment_text(param).is_empty() {
            continue;
        }
        indexes.push(index);
        names.insert(name.to_string());
    }
    (indexes, names)
}

/// Whether a body may read a local variable without naming it: through
/// `compact()`, `func_get_args()`, a variable variable, a call through a
/// variable, an include or eval.
pub fn reads_scope_indirectly(body: &Node<'_>) -> bool {
    scope_usage(body).is_none()
}

/// The variable names a body mentions, none when it reads its scope another way.
fn scope_usage<'a>(body: &Node<'a>) -> Option<HashSet<&'a str>> {
    let mut names = HashSet::new();
    let mut opaque = false;
    inspect(body, &mut |node| {
        match node {
            Node::ExprVariable(variable) => match identifier_name(variable.name.as_ref()) {
                Some(name) => {
                    names.insert(name);
                }
                None => opaque = true,
            },
            Node::ExprFunctionCall(call) => {
                let name = match call.function.as_ref() {
                    Some(function @ (Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_))) => {
                        last_name_part(Some(function))
                    }
                    _ => "",
                };
                if name.is_empty() || SCOPE_READERS.contains(&name.to_lowercase().as_str()) {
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
