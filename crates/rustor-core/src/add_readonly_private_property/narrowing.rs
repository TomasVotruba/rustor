//! Finds the properties PHPStan would see with another type once readonly: it then
//! trusts the type the constructor assigns over the declared one.

use std::collections::HashSet;

use php_parser::ast::{Node, StmtClassMethod};
use php_parser::token::{Token, TokenId};

use super::is_this_fetch;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::for_each_token;
use rustor_base::rule::internal::symfony::is_constant_expression;

/// The properties a top-level constructor statement assigns a constant value,
/// as `$this->code !== -1` becomes always false, or assigns under a
/// `@phpstan-ignore`, as the assigned type does not match the declared one.
pub(super) fn narrowed_names<'a>(constructor: &StmtClassMethod<'a>) -> HashSet<&'a str> {
    let mut names = HashSet::new();
    let Some(Node::StmtStmtList(body)) = &constructor.stmt else {
        return names;
    };
    let statements = body.stmts.as_deref().unwrap_or_default();
    for (index, statement) in statements.iter().enumerate() {
        let Node::StmtExpression(expression) = statement else {
            continue;
        };
        let mut assigned = std::vec::Vec::new();
        let mut value = expression.expr.as_ref();
        while let Some(Node::ExprAssign(assign)) = value {
            if let Some(target @ Node::ExprPropertyFetch(fetch)) = assign.var.as_ref()
                && is_this_fetch(target)
                && let Some(name) = identifier_name(fetch.prop.as_ref())
            {
                assigned.push(name);
            }
            value = assign.expr.as_ref();
        }
        if assigned.is_empty() {
            continue;
        }
        let next = match statements.get(index + 1) {
            Some(next) => first_token(next),
            None => body.close_curly_bracket_tkn,
        };
        if value.is_some_and(is_constant_value) || is_ignored(statement, next) {
            names.extend(assigned);
        }
    }
    names
}

/// Whether the expression always has the same value, signed numbers and arrays
/// of such values included.
fn is_constant_value(expr: &Node<'_>) -> bool {
    match expr {
        Node::ExprUnaryMinus(minus) => minus.expr.as_ref().is_some_and(is_constant_value),
        Node::ExprUnaryPlus(plus) => plus.expr.as_ref().is_some_and(is_constant_value),
        Node::ExprArray(array) => array.items.iter().flatten().all(|item| match item {
            Node::ExprArrayItem(item) => {
                item.ampersand_tkn.is_none()
                    && item.key.as_ref().is_none_or(is_constant_value)
                    && item.val.as_ref().is_none_or(is_constant_value)
            }
            _ => false,
        }),
        _ => is_constant_expression(expr),
    }
}

/// Whether a `@phpstan-ignore` comment sits above the statement, inside it or
/// after it on its last line.
fn is_ignored(statement: &Node<'_>, next: Option<&Token<'_>>) -> bool {
    let mut ignored = false;
    let mut is_first = true;
    for_each_token(statement, &mut |token| {
        let (_, own) = split_at_line_end(token);
        let comments = if is_first {
            own
        } else {
            token.free_floating.unwrap_or_default()
        };
        is_first = false;
        ignored |= comments.iter().any(is_ignore_comment);
    });
    ignored || next.is_some_and(|next| split_at_line_end(next).0.iter().any(is_ignore_comment))
}

/// The token's leading trivia, split into what still belongs to the line of the
/// token before and what comes below it.
fn split_at_line_end<'t, 'a>(token: &'t Token<'a>) -> (&'t [Token<'a>], &'t [Token<'a>]) {
    let trivia = token.free_floating.unwrap_or_default();
    let line_end = trivia
        .iter()
        .position(|trivia| trivia.bytes().contains(&b'\n'))
        .map_or(trivia.len(), |index| index + 1);
    trivia.split_at(line_end)
}

fn is_ignore_comment(trivia: &Token<'_>) -> bool {
    matches!(trivia.id, TokenId::T_COMMENT | TokenId::T_DOC_COMMENT)
        && String::from_utf8_lossy(trivia.bytes()).contains("@phpstan-ignore")
}

fn first_token<'a>(node: &Node<'a>) -> Option<&'a Token<'a>> {
    let mut first = None;
    for_each_token(node, &mut |token| {
        first.get_or_insert(token);
    });
    first
}
