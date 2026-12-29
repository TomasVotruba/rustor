//! Replaces an `if` whose condition always holds, or never holds, by the
//! branch that runs: the body moves out one level, the else body takes its
//! place, or the whole statement goes. The caller decides which branch runs
//! and vouches the condition is safe to drop. An alternative-syntax `if`, a
//! branch declaring a function or class-like, and any rewrite that would drop
//! a comment are declined. A comment closing the kept branch moves out after
//! its statements.

use std::collections::HashSet;

use php_parser::ast::{Arena, IntoNode, Node, StmtIf, StmtNop, Vec};
use php_parser::token::{Token, TokenId};
use php_parser::visitor::leading::leading_token_mut;

use super::blankline::collapse_before;
use super::nodeutil::node_id;
use super::nodewalk::{
    comment_text, indentation, leading_token, reindent, remove_statements, rewrite_statements, token_comments,
};
use super::tokens;
use crate::rector::FileContext;

/// The part of an `if` that survives.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Branch {
    /// Leaves the `if` alone.
    #[default]
    Keep,
    /// Keeps the if body: the condition always holds.
    Body,
    /// Keeps the else body, or nothing when there is none: the condition
    /// never holds.
    Else,
}

/// Hands every `if` statement of the tree to decide and replaces it by the
/// surviving branch, then descends into what it kept.
pub fn rewrite<'a>(context: &FileContext<'a>, root: &mut Node<'a>, decide: &mut dyn FnMut(&StmtIf<'a>) -> Branch) {
    rewrite_statements(root, &mut |statements| {
        let all = std::mem::replace(statements, Vec::new_in(context.arena));
        *statements = rewrite_list(context, all, decide);
    });
}

fn rewrite_list<'a>(
    context: &FileContext<'a>,
    statements: Vec<'a, Node<'a>>,
    decide: &mut dyn FnMut(&StmtIf<'a>) -> Branch,
) -> Vec<'a, Node<'a>> {
    let arena = context.arena;
    let count = statements.len();
    let mut kept = Vec::new_in(arena);
    let mut removed = HashSet::new();
    let mut collapse_next = false;
    for (index, mut statement) in statements.into_iter().enumerate() {
        if std::mem::take(&mut collapse_next) {
            collapse_before(arena, &mut statement);
        }
        let Some(mut replacement) = replace(arena, &mut statement, decide) else {
            kept.push(statement);
            continue;
        };
        if replacement.is_empty() {
            removed.insert(node_id(&statement));
            kept.push(statement);
            continue;
        }
        if replacement.len() > 1 {
            // spaced the way php-parser prints a statement turned into several:
            // each on the next line, the gap ahead of the `if` kept only when it
            // opens the list, and then the gap ahead of the next statement goes
            for moved in &mut replacement[1..] {
                collapse_before(arena, moved);
            }
            if index > 0 {
                collapse_before(arena, &mut replacement[0]);
            } else if index + 1 < count {
                collapse_next = true;
            }
        }
        if let [only] = replacement.as_slice() {
            context.mark_replacement(only);
        }
        // the moved statements may hold an `if` to rewrite in turn
        let mut moved = Vec::new_in(arena);
        moved.extend(replacement);
        kept.extend(rewrite_list(context, moved, decide));
    }
    if !removed.is_empty() {
        remove_statements(arena, &mut kept, &mut |statement| removed.contains(&node_id(statement)));
    }
    kept
}

/// What an `if` turns into, an empty list to remove it, or none to keep it.
fn replace<'a>(
    arena: &'a Arena,
    statement: &mut Node<'a>,
    decide: &mut dyn FnMut(&StmtIf<'a>) -> Branch,
) -> Option<std::vec::Vec<Node<'a>>> {
    let outer_indent = indentation(statement);
    let Node::StmtIf(if_node) = statement else {
        return None;
    };
    if if_node.colon_tkn.is_some() {
        return None;
    }
    match decide(if_node) {
        Branch::Body => take_body(arena, if_node, &outer_indent),
        Branch::Else => take_else(arena, if_node, &outer_indent),
        Branch::Keep => None,
    }
}

fn take_body<'a>(arena: &'a Arena, if_node: &mut StmtIf<'a>, outer_indent: &str) -> Option<std::vec::Vec<Node<'a>>> {
    if if_node
        .else_if
        .iter()
        .flatten()
        .any(|else_if| !comment_text(else_if).is_empty())
    {
        return None;
    }
    if if_node
        .r#else
        .as_ref()
        .is_some_and(|node| !comment_text(node).is_empty())
        || condition_has_comment(if_node)
    {
        return None;
    }
    move_out(arena, if_node.if_tkn, &mut if_node.stmt, outer_indent)
}

fn take_else<'a>(arena: &'a Arena, if_node: &mut StmtIf<'a>, outer_indent: &str) -> Option<std::vec::Vec<Node<'a>>> {
    if if_node.else_if.as_ref().is_some_and(|else_if| !else_if.is_empty())
        || if_node.stmt.as_ref().is_some_and(|stmt| !comment_text(stmt).is_empty())
        || condition_has_comment(if_node)
    {
        return None;
    }
    let if_tkn = if_node.if_tkn;
    match &mut if_node.r#else {
        None => token_comments(if_tkn).is_empty().then(std::vec::Vec::new),
        Some(Node::StmtElse(else_node))
            if else_node.colon_tkn.is_none() && token_comments(else_node.else_tkn).is_empty() =>
        {
            move_out(arena, if_tkn, &mut else_node.stmt, outer_indent)
        }
        Some(_) => None,
    }
}

fn condition_has_comment(if_node: &StmtIf<'_>) -> bool {
    !token_comments(if_node.open_parenthesis_tkn).is_empty()
        || if_node.cond.as_ref().is_some_and(|cond| !comment_text(cond).is_empty())
        || !token_comments(if_node.close_parenthesis_tkn).is_empty()
}

/// A branch's statements moved out to the level of the `if`; the first one
/// takes over the whitespace and comments ahead of the `if`.
fn move_out<'a>(
    arena: &'a Arena,
    if_tkn: Option<&'a Token<'a>>,
    branch: &mut Option<Node<'a>>,
    outer_indent: &str,
) -> Option<std::vec::Vec<Node<'a>>> {
    // judge everything before taking the branch apart
    let mut closing = None;
    {
        let branch_node = branch.as_ref()?;
        let statements = match branch_node {
            Node::StmtStmtList(block) => {
                if !token_comments(block.open_curly_bracket_tkn).is_empty() {
                    return None;
                }
                if !token_comments(block.close_curly_bracket_tkn).is_empty() {
                    closing = block.close_curly_bracket_tkn;
                }
                block.stmts.as_deref().unwrap_or_default()
            }
            _ => std::slice::from_ref(branch_node),
        };
        if statements.iter().any(is_declaration) {
            return None;
        }
        if statements.is_empty() && closing.is_none() {
            return token_comments(if_tkn).is_empty().then(std::vec::Vec::new);
        }
        if statements.first().is_some_and(|first| leading_token(first).is_none()) {
            return None;
        }
    }

    let mut statements: std::vec::Vec<Node<'a>> = match branch {
        Some(Node::StmtStmtList(block)) => block
            .stmts
            .take()
            .map(|stmts| stmts.into_iter().collect())
            .unwrap_or_default(),
        _ => branch.take().into_iter().collect(),
    };
    let mut inner_indent = String::new();
    if let Some(closing) = closing {
        let (comment, indent) = comment_statement(arena, closing, !statements.is_empty());
        inner_indent = indent;
        if let Some(first) = statements.first() {
            inner_indent = indentation(first);
        }
        statements.push(comment);
    } else if let Some(first) = statements.first() {
        inner_indent = indentation(first);
    }

    for statement in &mut statements {
        reindent(arena, statement, &inner_indent, outer_indent);
    }

    let first = leading_token_mut(statements.first_mut()?)?;
    let mut rest = first.free_floating.unwrap_or_default();
    if rest.first().is_some_and(|trivia| trivia.id == TokenId::T_WHITESPACE) {
        rest = &rest[1..];
    }
    let mut trivia: std::vec::Vec<Token<'a>> = if_tkn
        .and_then(|token| token.free_floating)
        .unwrap_or_default()
        .to_vec();
    trivia.extend_from_slice(rest);
    let trivia: &'a [Token<'a>] = arena.alloc_slice_copy(&trivia);
    *first = tokens::with_trivia(arena, first, Some(trivia));
    Some(statements)
}

/// Turns the comments ahead of a block's closing brace into an empty
/// statement printing only them, and returns the indentation of the first.
/// The whitespace after the last comment stays with the brace. After moved
/// statements, php-parser inserts the comment without its line break; the
/// statement or brace after it brings its own.
pub fn comment_statement<'a>(arena: &'a Arena, closing: &'a Token<'a>, trim_line_break: bool) -> (Node<'a>, String) {
    let trivia = closing.free_floating.unwrap_or_default();
    let last = trivia
        .iter()
        .rposition(|item| item.id == TokenId::T_COMMENT || item.id == TokenId::T_DOC_COMMENT)
        .unwrap_or(0);
    let mut indent = String::new();
    if let Some(first) = trivia.first()
        && first.id == TokenId::T_WHITESPACE
    {
        let text = String::from_utf8_lossy(first.bytes()).into_owned();
        indent = text[text.rfind('\n').map_or(0, |index| index + 1)..].to_string();
    }
    let mut comments = trivia[..=last].to_vec();
    if trim_line_break && let Some(comment) = comments.last_mut() {
        let value: &'a [u8] = comment.value.unwrap_or_default();
        let end = value.len()
            - value
                .iter()
                .rev()
                .take_while(|&&byte| byte == b'\r' || byte == b'\n')
                .count();
        comment.value = Some(&value[..end]);
    }
    let comments: &'a [Token<'a>] = arena.alloc_slice_copy(&comments);
    let semicolon = arena.alloc(Token {
        id: TokenId::char(b';'),
        value: None,
        position: None,
        free_floating: Some(comments),
    });
    let statement = StmtNop {
        semi_colon_tkn: Some(semicolon),
        ..Default::default()
    }
    .node(arena);
    (statement, indent)
}

fn is_declaration(statement: &Node<'_>) -> bool {
    matches!(
        statement,
        Node::StmtFunction(_) | Node::StmtClass(_) | Node::StmtInterface(_) | Node::StmtTrait(_) | Node::StmtEnum(_)
    )
}

#[cfg(test)]
mod tests {
    use php_parser::ast::{Node, StmtIf};

    use super::{Branch, rewrite};
    use crate::rector::FileContext;
    use crate::rule::internal::funccall::is_constant;
    use crate::testing::{print, with_root};

    /// Keeps the body of `if (true)` and the else of `if (false)`.
    fn decide_by_constant(if_node: &StmtIf<'_>) -> Branch {
        match if_node.cond.as_ref() {
            Some(cond) if is_constant(cond, "true") => Branch::Body,
            Some(cond) if is_constant(cond, "false") => Branch::Else,
            _ => Branch::Keep,
        }
    }

    fn check(source: &str, expected: &str) {
        let actual = with_root(source, |arena, root: &mut Node<'_>| {
            let context = FileContext::new(arena, root);
            rewrite(&context, root, &mut decide_by_constant);
            print(root)
        });
        assert_eq!(actual, expected, "\nexpected:\n{expected}\n\ngot:\n{actual}");
    }

    #[test]
    fn moves_the_body_out_one_level() {
        check(
            "<?php\nfunction run()\n{\n    echo 0;\n\n    if (true) {\n        echo 1;\n        echo 2;\n    } else {\n        echo 3;\n    }\n}",
            "<?php\nfunction run()\n{\n    echo 0;\n    echo 1;\n    echo 2;\n}",
        );
    }

    #[test]
    fn keeps_the_else_body_of_a_never_holding_condition() {
        check(
            "<?php\nif (false) {\n    echo 1;\n} else {\n    echo 2;\n}",
            "<?php\necho 2;",
        );
    }

    #[test]
    fn removes_a_never_holding_if_without_else() {
        check(
            "<?php\necho 0;\nif (false) {\n    echo 1;\n}\necho 2;",
            "<?php\necho 0;\necho 2;",
        );
    }

    #[test]
    fn carries_a_comment_ahead_of_the_if_to_the_first_statement() {
        check("<?php\n// note\nif (true) {\n    echo 1;\n}", "<?php\n// note\necho 1;");
    }

    #[test]
    fn moves_a_comment_closing_the_body_out_after_its_statements() {
        check(
            "<?php\nfunction run()\n{\n    if (true) {\n        echo 1;\n        /* done */\n    }\n    echo 2;\n}",
            "<?php\nfunction run()\n{\n    echo 1;\n    /* done */\n    echo 2;\n}",
        );
    }

    #[test]
    fn moves_the_comment_of_a_body_holding_nothing_else_out() {
        check(
            "<?php\nfunction run()\n{\n    if (true) {\n        /* nothing */\n    }\n}",
            "<?php\nfunction run()\n{\n    /* nothing */\n}",
        );
    }

    #[test]
    fn keeps_an_if_whose_removal_would_drop_its_comment() {
        check(
            "<?php\n// note\nif (false) {\n    echo 1;\n}",
            "<?php\n// note\nif (false) {\n    echo 1;\n}",
        );
    }

    #[test]
    fn keeps_an_if_whose_dropped_else_holds_a_comment() {
        check(
            "<?php\nif (true) {\n    echo 1;\n} else {\n    // fallback\n}",
            "<?php\nif (true) {\n    echo 1;\n} else {\n    // fallback\n}",
        );
    }

    #[test]
    fn keeps_a_never_holding_if_with_an_elseif() {
        check(
            "<?php\nif (false) {\n    echo 1;\n} elseif ($a) {\n    echo 2;\n}",
            "<?php\nif (false) {\n    echo 1;\n} elseif ($a) {\n    echo 2;\n}",
        );
    }

    #[test]
    fn keeps_a_body_declaring_a_function() {
        check(
            "<?php\nif (true) {\n    function run() {}\n}",
            "<?php\nif (true) {\n    function run() {}\n}",
        );
    }

    #[test]
    fn unwraps_a_body_without_braces() {
        check(
            "<?php\nfunction run()\n{\n    if (true)\n        return 1;\n}",
            "<?php\nfunction run()\n{\n    return 1;\n}",
        );
    }

    #[test]
    fn joins_several_moved_statements_on_single_lines_as_php_parser_inserts_them() {
        check(
            "<?php\nfunction run()\n{\n    if (true) {\n        echo 1;\n\n        echo 2;\n        // closing\n    }\n\n    echo 3;\n}",
            "<?php\nfunction run()\n{\n    echo 1;\n    echo 2;\n    // closing\n    echo 3;\n}",
        );
    }

    #[test]
    fn unwraps_nested_ifs() {
        check(
            "<?php\nif (true) {\n    if (true) {\n        echo 1;\n    }\n}",
            "<?php\necho 1;",
        );
    }
}
