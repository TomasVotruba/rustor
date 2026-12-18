//! Finds the properties PHPStan would see with another type once readonly: it then
//! trusts the type the constructor assigns over the declared one.

use std::collections::HashSet;

use php_parser::ast::{Node, StmtClassMethod};
use php_parser::token::{Token, TokenId};

use super::is_this_fetch;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::for_each_token;

/// The properties a top-level constructor statement assigns a constant value,
/// as `$this->code !== -1` becomes always false, or assigns under a
/// `@phpstan-ignore`, as the assigned type does not match the declared one.
pub(super) fn narrowed_names<'a>(class: &Node<'_>, constructor: &StmtClassMethod<'a>) -> HashSet<&'a str> {
    let mut names = HashSet::new();
    let Some(Node::StmtStmtList(body)) = &constructor.stmt else {
        return names;
    };
    let ignored_lines = ignored_lines(class);
    for statement in body.stmts.iter().flatten() {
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
                let is_ignored = assign.position.as_ref().is_some_and(|position| {
                    ignored_lines
                        .iter()
                        .any(|ignored| ignored.covers(position.start_line, position.end_line))
                });
                assigned.push((name, is_ignored));
            }
            value = assign.expr.as_ref();
        }
        let is_constant = value.is_some_and(is_constant_value);
        names.extend(
            assigned
                .into_iter()
                .filter(|(_, is_ignored)| is_constant || *is_ignored)
                .map(|(name, _)| name),
        );
    }
    names
}

/// Whether the expression always has the same value, as Rector's `ExprAnalyzer::isDynamicExpr()`
/// tells: one sign is unwrapped, an operation on constants counts as dynamic.
fn is_constant_value(expr: &Node<'_>) -> bool {
    match without_brackets(expr) {
        Node::ExprUnaryMinus(minus) => minus.expr.as_ref().is_some_and(is_constant_operand),
        Node::ExprUnaryPlus(plus) => plus.expr.as_ref().is_some_and(is_constant_operand),
        expr => is_constant_operand(expr),
    }
}

fn is_constant_operand(expr: &Node<'_>) -> bool {
    match without_brackets(expr) {
        Node::ScalarString(_)
        | Node::ScalarLnumber(_)
        | Node::ScalarDnumber(_)
        | Node::ScalarMagicConstant(_)
        | Node::ExprConstFetch(_) => true,
        Node::ScalarHeredoc(heredoc) => heredoc
            .parts
            .iter()
            .flatten()
            .all(|part| matches!(part, Node::ScalarEncapsedStringPart(_))),
        // the parser reads `static` as an identifier, so it is no name here
        Node::ExprClassConstFetch(fetch) => {
            matches!(fetch.r#const, Some(Node::Identifier(_)))
                && matches!(
                    fetch.class,
                    Some(Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_))
                )
        }
        Node::ExprArray(array) => array.items.iter().flatten().all(|item| match item {
            Node::ExprArrayItem(item) => {
                item.key
                    .as_ref()
                    .is_none_or(|key| matches!(key, Node::ScalarString(_) | Node::ScalarLnumber(_)))
                    && item.val.as_ref().is_none_or(is_constant_value)
            }
            _ => false,
        }),
        _ => false,
    }
}

fn without_brackets<'t, 'a>(mut expr: &'t Node<'a>) -> &'t Node<'a> {
    while let Node::ExprBrackets(brackets) = expr
        && let Some(inner) = brackets.expr.as_ref()
    {
        expr = inner;
    }
    expr
}

/// A source line holding `@phpstan-ignore` in a comment.
struct IgnoredLine {
    line: i32,
    /// Whether nothing but the comment is on the line, so it speaks of the line below.
    is_comment_only: bool,
}

impl IgnoredLine {
    fn covers(&self, start_line: i32, end_line: i32) -> bool {
        (start_line..=end_line).contains(&self.line) || (self.is_comment_only && self.line == start_line - 1)
    }
}

fn ignored_lines(class: &Node<'_>) -> Vec<IgnoredLine> {
    let mut ignored = Vec::new();
    // the line the last token or comment ends on
    let mut occupied_line = 0;
    for_each_token(class, &mut |token| {
        for trivia in token.free_floating.unwrap_or_default() {
            if !matches!(trivia.id, TokenId::T_COMMENT | TokenId::T_DOC_COMMENT) {
                continue;
            }
            let Some(position) = &trivia.position else {
                continue;
            };
            collect_ignored(trivia, position.start_line, occupied_line, &mut ignored);
            occupied_line = position.end_line;
        }
        if let Some(position) = &token.position {
            occupied_line = position.end_line;
        }
    });
    ignored
}

fn collect_ignored(comment: &Token<'_>, start_line: i32, occupied_line: i32, ignored: &mut Vec<IgnoredLine>) {
    let text = String::from_utf8_lossy(comment.bytes());
    for (line, content) in (start_line..).zip(text.lines()) {
        if content.contains("@phpstan-ignore") {
            ignored.push(IgnoredLine {
                line,
                is_comment_only: if line == start_line {
                    occupied_line != start_line
                } else {
                    content.trim_start().starts_with('*')
                },
            });
        }
    }
}
