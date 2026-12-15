//! Splits an `if` whose body always leaves - it ends in a return, throw,
//! continue or exit - away from the branches after it. The else body moves out
//! one level below the if; a first elseif becomes a separate if, which is then
//! checked the same way. Only brace-delimited blocks are touched, and an else
//! whose moved code holds a declaration, a multi-line token or a comment on its
//! own braces is left alone.

use std::collections::HashMap;

use php_parser::ast::{Arena, IntoNode, Node, StmtIf, Vec};
use php_parser::token::{Token, TokenId};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::blankline;
use rustor_base::rule::internal::nodewalk::{for_each_token, inspect_mut, leading_token, reindent};
use rustor_base::rule::internal::tokens;

/// Drops the else after an if that always leaves.
#[derive(Default)]
pub struct RemoveAlwaysElse;

impl RemoveAlwaysElse {
    pub fn new() -> Self {
        RemoveAlwaysElse
    }
}

impl Rule for RemoveAlwaysElse {
    fn name(&self) -> &'static str {
        "remove-always-else"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        // every if made from an elseif, by address, with the statement count of
        // the body it took the place of
        let mut promoted = HashMap::new();
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let statements = match node {
                Node::Root(node) => &mut node.stmts,
                Node::StmtStmtList(node) => &mut node.stmts,
                Node::StmtFunction(node) => &mut node.stmts,
                Node::ExprClosure(node) => &mut node.stmts,
                Node::StmtNamespace(node) => &mut node.stmts,
                Node::StmtCase(node) => &mut node.stmts,
                Node::StmtDefault(node) => &mut node.stmts,
                Node::StmtTry(node) => &mut node.stmts,
                Node::StmtCatch(node) => &mut node.stmts,
                Node::StmtFinally(node) => &mut node.stmts,
                _ => return true,
            };
            if let Some(statements) = statements {
                let all = std::mem::replace(statements, Vec::new_in(arena));
                *statements = split(arena, all, false, &mut promoted, &mut changed);
            }
            true
        });
        if promoted.is_empty() {
            return changed;
        }
        inspect_mut(root, &mut |node| {
            if let Some(replaced_count) = promoted.get(&address(node))
                && let Node::StmtIf(if_node) = node
            {
                respace(arena, if_node, *replaced_count);
            }
            true
        });
        true
    }
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

/// What follows an always-leaving if body once detached.
enum Detached<'a> {
    /// The if made from the first elseif
    ElseIf(Node<'a>),
    /// The statements of the else
    Else(Vec<'a, Node<'a>>),
}

/// Splits the ifs of a list, spaced the way php-parser prints the changed list: only the last if of a chain keeps
/// the blank line ahead of it, every statement added around it starts the next line. Moved statements are all added.
fn split<'a>(
    arena: &'a Arena,
    statements: Vec<'a, Node<'a>>,
    moved: bool,
    promoted: &mut HashMap<usize, usize>,
    changed: &mut bool,
) -> Vec<'a, Node<'a>> {
    let mut result = Vec::new_in(arena);
    for mut statement in statements {
        if moved {
            blankline::collapse_before(arena, &mut statement);
        }
        let after_blank_line = !result.is_empty() && has_blank_line_before(&statement);
        let mut is_chain = false;
        let moved_out = loop {
            let detached = match &mut statement {
                Node::StmtIf(if_node) => split_if(arena, if_node, promoted),
                _ => None,
            };
            match detached {
                Some(Detached::ElseIf(next)) => {
                    let mut leaving = std::mem::replace(&mut statement, next);
                    if !is_chain && after_blank_line {
                        blankline::collapse_before(arena, &mut leaving);
                    }
                    blankline::collapse_before(arena, &mut statement);
                    result.push(leaving);
                    is_chain = true;
                }
                Some(Detached::Else(moved_out)) => break Some(moved_out),
                None => break None,
            }
        };
        if is_chain && after_blank_line {
            blankline::insert_before(arena, &mut statement);
        }
        result.push(statement);
        *changed |= is_chain || moved_out.is_some();
        if let Some(moved_out) = moved_out {
            result.extend(split(arena, moved_out, true, promoted, changed));
        }
    }
    result
}

/// Whether a blank line sits right ahead of the statement, or of its comment.
fn has_blank_line_before(statement: &Node<'_>) -> bool {
    leading_token(statement)
        .and_then(|token| token.free_floating)
        .and_then(|trivia| trivia.first())
        .is_some_and(|first| {
            first.id == TokenId::T_WHITESPACE && first.bytes().iter().filter(|&&byte| byte == b'\n').count() > 1
        })
}

/// Detaches what follows an always-leaving if body.
fn split_if<'a>(
    arena: &'a Arena,
    if_node: &mut StmtIf<'a>,
    promoted: &mut HashMap<usize, usize>,
) -> Option<Detached<'a>> {
    if if_node.colon_tkn.is_some() || !always_leaves(if_node.stmt.as_ref()) {
        return None;
    }
    let indent = line_indent(if_node.if_tkn)?;
    if if_node.else_if.as_ref().is_some_and(|else_ifs| !else_ifs.is_empty()) {
        return promote_else_if(arena, if_node, &indent, promoted).map(Detached::ElseIf);
    }
    if if_node.r#else.is_some() {
        return unwrap_else(arena, if_node, &indent).map(Detached::Else);
    }
    None
}

/// Turns the first elseif into an if of its own, taking the rest of the chain
/// with it.
fn promote_else_if<'a>(
    arena: &'a Arena,
    if_node: &mut StmtIf<'a>,
    indent: &str,
    promoted: &mut HashMap<usize, usize>,
) -> Option<Node<'a>> {
    let else_ifs = if_node.else_if.as_mut()?;
    let Some(Node::StmtElseIf(else_if)) = else_ifs.first() else {
        return None;
    };
    if else_if.colon_tkn.is_some() {
        return None;
    }
    let mut leading = else_if.else_if_tkn.and_then(|token| token.free_floating);
    if !trivia_text(leading).contains('\n') {
        if has_comment(else_if.else_if_tkn) {
            return None;
        }
        leading = tokens::whitespace(arena, &format!("\n{indent}"));
    }
    let mut rest = Vec::new_in(arena);
    let mut drained = std::mem::replace(else_ifs, Vec::new_in(arena)).into_iter();
    let Some(Node::StmtElseIf(else_if)) = drained.next() else {
        return None;
    };
    rest.extend(drained);
    let new_if = StmtIf {
        if_tkn: Some(tokens::with_trivia(
            arena,
            tokens::token(arena, TokenId::T_IF, "if"),
            leading,
        )),
        open_parenthesis_tkn: else_if.open_parenthesis_tkn,
        cond: else_if.cond.take(),
        close_parenthesis_tkn: else_if.close_parenthesis_tkn,
        stmt: else_if.stmt.take(),
        else_if: Some(rest),
        r#else: if_node.r#else.take(),
        ..Default::default()
    }
    .node(arena);
    if_node.else_if = None;
    // Rector builds a fresh if for the leaving branch, printed afresh
    collapse_body(arena, if_node.stmt.as_mut());
    promoted.insert(address(&new_if), statement_count(if_node.stmt.as_ref()));
    Some(new_if)
}

/// Lays out an if made from an elseif the way Rector prints it: a remaining
/// elseif that leaves or is empty, and the else, each start a line of their
/// own; the body is printed afresh when no elseif stays inside or its length
/// differs from the one it replaced, and always when the if itself leaves.
fn respace<'a>(arena: &'a Arena, promoted: &mut StmtIf<'a>, replaced_count: usize) {
    if always_leaves(promoted.stmt.as_ref()) {
        collapse_body(arena, promoted.stmt.as_mut());
        return;
    }
    let Some(indent) = line_indent(promoted.if_tkn) else {
        return;
    };
    let mut kept_else_ifs = 0;
    for branch in promoted.else_if.iter_mut().flatten() {
        let Node::StmtElseIf(else_if) = branch else {
            continue;
        };
        if always_leaves(else_if.stmt.as_ref()) || statement_count(else_if.stmt.as_ref()) == 0 {
            start_line(arena, &mut else_if.else_if_tkn, &indent);
            continue;
        }
        kept_else_ifs += 1;
    }
    if let Some(Node::StmtElse(else_node)) = &mut promoted.r#else {
        start_line(arena, &mut else_node.else_tkn, &indent);
    }
    if kept_else_ifs == 0 || statement_count(promoted.stmt.as_ref()) != replaced_count {
        collapse_body(arena, promoted.stmt.as_mut());
    }
}

/// Moves a keyword that follows a closing brace on the same line to a line of
/// its own.
fn start_line<'a>(arena: &'a Arena, keyword: &mut Option<&'a Token<'a>>, indent: &str) {
    let Some(token) = *keyword else {
        return;
    };
    if trivia_text(token.free_floating).contains('\n') {
        return;
    }
    *keyword = Some(tokens::with_trivia(
        arena,
        token,
        tokens::whitespace(arena, &format!("\n{indent}")),
    ));
}

/// Drops the blank lines between the statements of a block.
fn collapse_body<'a>(arena: &'a Arena, body: Option<&mut Node<'a>>) {
    if let Some(Node::StmtStmtList(list)) = body {
        blankline::collapse(
            arena,
            list.stmts.as_deref_mut().unwrap_or_default(),
            &mut list.close_curly_bracket_tkn,
        );
    }
}

fn statement_count(body: Option<&Node<'_>>) -> usize {
    match body {
        Some(Node::StmtStmtList(list)) => list.stmts.as_ref().map_or(0, |stmts| stmts.len()),
        _ => 1,
    }
}

/// Removes the else and gives its statements, reindented to the if's level.
fn unwrap_else<'a>(arena: &'a Arena, if_node: &mut StmtIf<'a>, indent: &str) -> Option<Vec<'a, Node<'a>>> {
    let Some(Node::StmtElse(else_node)) = &mut if_node.r#else else {
        return None;
    };
    if else_node.colon_tkn.is_some() {
        return None;
    }
    let Some(Node::StmtStmtList(body)) = &mut else_node.stmt else {
        return None;
    };
    if has_comment(else_node.else_tkn)
        || has_comment(body.open_curly_bracket_tkn)
        || has_comment(body.close_curly_bracket_tkn)
    {
        return None;
    }
    let statements = body.stmts.as_deref_mut().unwrap_or_default();
    // a declaration inside an else is conditional; moved out it would be hoisted
    if statements.iter().any(|statement| {
        matches!(
            statement,
            Node::StmtFunction(_)
                | Node::StmtClass(_)
                | Node::StmtInterface(_)
                | Node::StmtTrait(_)
                | Node::StmtEnum(_)
        )
    }) {
        return None;
    }
    if !reindent_statements(arena, statements, indent) {
        return None;
    }
    let moved = body.stmts.take().unwrap_or_else(|| Vec::new_in(arena));
    if_node.r#else = None;
    Some(moved)
}

/// Whether a block never falls through its end: its last statement returns,
/// throws, continues or exits, or is an if/elseif/else whose branches all do.
fn always_leaves(node: Option<&Node<'_>>) -> bool {
    let Some(Node::StmtStmtList(list)) = node else {
        return false;
    };
    match list.stmts.as_deref().and_then(|stmts| stmts.last()) {
        Some(Node::StmtReturn(_) | Node::StmtThrow(_) | Node::StmtContinue(_)) => true,
        Some(Node::StmtExpression(last)) => matches!(last.expr, Some(Node::ExprThrow(_) | Node::ExprExit(_))),
        Some(Node::StmtIf(last)) => {
            let Some(Node::StmtElse(else_node)) = &last.r#else else {
                return false;
            };
            always_leaves(last.stmt.as_ref())
                && always_leaves(else_node.stmt.as_ref())
                && last
                    .else_if
                    .iter()
                    .flatten()
                    .all(|branch| matches!(branch, Node::StmtElseIf(else_if) if always_leaves(else_if.stmt.as_ref())))
        }
        _ => false,
    }
}

/// Shifts statements nested one level deeper than indent back to it. Changes
/// nothing and reports false when the code holds a multi-line token or the
/// nesting cannot be read.
fn reindent_statements<'a>(arena: &'a Arena, statements: &mut [Node<'a>], indent: &str) -> bool {
    let Some(first) = statements.first() else {
        return true;
    };
    let Some(body_indent) = line_indent(leading_token(first)) else {
        return false;
    };
    if body_indent.len() <= indent.len() || !body_indent.starts_with(indent) {
        return false;
    }
    let mut readable = true;
    for statement in statements.iter() {
        for_each_token(statement, &mut |token| {
            if token.bytes().iter().any(|&byte| byte == b'\n' || byte == b'\r')
                || token.free_floating.unwrap_or_default().iter().any(|trivia| {
                    !matches!(
                        trivia.id,
                        TokenId::T_WHITESPACE | TokenId::T_COMMENT | TokenId::T_DOC_COMMENT
                    )
                })
            {
                readable = false;
            }
        });
    }
    if !readable {
        return false;
    }
    for statement in statements.iter_mut() {
        reindent(arena, statement, &body_indent, indent);
    }
    true
}

/// The indentation a token starts its line with, none when it does not start
/// a line.
fn line_indent(token: Option<&Token<'_>>) -> Option<String> {
    let text = trivia_text(token?.free_floating);
    let newline = text.rfind('\n')?;
    let indent = &text[newline + 1..];
    indent
        .chars()
        .all(|character| character == ' ' || character == '\t')
        .then(|| indent.to_string())
}

fn trivia_text(trivia: tokens::Trivia<'_>) -> String {
    let mut bytes = std::vec::Vec::new();
    for item in trivia.unwrap_or_default() {
        bytes.extend_from_slice(item.bytes());
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn has_comment(carrier: Option<&Token<'_>>) -> bool {
    carrier
        .and_then(|carrier| carrier.free_floating)
        .unwrap_or_default()
        .iter()
        .any(|trivia| trivia.id == TokenId::T_COMMENT || trivia.id == TokenId::T_DOC_COMMENT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveAlwaysElse::new(), source, expected);
    }

    #[test]
    fn moves_the_else_body_out_after_a_throw() {
        check(
            r"<?php
class SomeClass
{
    public function run($value)
    {
        if ($value) {
            throw new \InvalidStateException;
        } else {
            $value = 10;

            return $value;
        }
    }
}",
            r"<?php
class SomeClass
{
    public function run($value)
    {
        if ($value) {
            throw new \InvalidStateException;
        }
        $value = 10;
        return $value;
    }
}",
        );
    }

    #[test]
    fn reindents_nested_blocks_chained_calls_and_comments() {
        check(
            r"<?php
function run($items)
{
    foreach ($items as $item) {
        if (!$item) {
            continue;
        } else {
            /**
             * keep me
             */
            $item
                ->save();
            if ($item->dirty) {
                // flush it
                $item->flush();
            }
        }
    }
}",
            r"<?php
function run($items)
{
    foreach ($items as $item) {
        if (!$item) {
            continue;
        }
        /**
         * keep me
         */
        $item
            ->save();
        if ($item->dirty) {
            // flush it
            $item->flush();
        }
    }
}",
        );
    }

    #[test]
    fn keeps_the_blank_line_ahead_of_the_last_if_of_a_chain_only() {
        check(
            "<?php\n$a = 1;\n\nif ($a) {\n    return 1;\n} elseif ($b) {\n    return 2;\n} elseif ($c) {\n    return 3;\n} else {\n    foo();\n\n    bar();\n}\n\nbaz();",
            "<?php\n$a = 1;\nif ($a) {\n    return 1;\n}\nif ($b) {\n    return 2;\n}\n\nif ($c) {\n    return 3;\n}\nfoo();\nbar();\n\nbaz();",
        );
    }

    #[test]
    fn prints_a_split_off_if_afresh_one_statement_a_line() {
        check(
            "<?php\nif ($a) {\n    $b = 1;\n\n    return $b;\n} elseif ($c) {\n    return 2;\n}",
            "<?php\nif ($a) {\n    $b = 1;\n    return $b;\n}\nif ($c) {\n    return 2;\n}",
        );
    }

    #[test]
    fn places_a_leaving_elseif_kept_after_a_non_leaving_one_on_its_own_line() {
        check(
            "<?php\nif ($a) {\n    return 1;\n} elseif ($b) {\n    echo 2;\n} elseif ($c) {\n    return 3;\n}",
            "<?php\nif ($a) {\n    return 1;\n}\nif ($b) {\n    echo 2;\n}\nelseif ($c) {\n    return 3;\n}",
        );
    }

    #[test]
    fn splits_an_elseif_chain_while_each_branch_leaves() {
        check(
            "<?php\nif ($a == 1) {\n    return 1;\n} elseif ($a == 2) {\n    return 2;\n} elseif ($a == 3) {\n    echo 3;\n} else {\n    return 4;\n}",
            "<?php\nif ($a == 1) {\n    return 1;\n}\nif ($a == 2) {\n    return 2;\n}\nif ($a == 3) {\n    echo 3;\n}\nelse {\n    return 4;\n}",
        );
    }

    #[test]
    fn splits_inside_try_catch_and_finally() {
        check(
            "<?php\ntry {\n    if ($a) {\n        return 1;\n    } else {\n        foo();\n    }\n} catch (E $e) {\n    if ($a) {\n        return 1;\n    } else {\n        foo();\n    }\n} finally {\n    if ($a) {\n        return 1;\n    } else {\n        foo();\n    }\n}",
            "<?php\ntry {\n    if ($a) {\n        return 1;\n    }\n    foo();\n} catch (E $e) {\n    if ($a) {\n        return 1;\n    }\n    foo();\n} finally {\n    if ($a) {\n        return 1;\n    }\n    foo();\n}",
        );
    }

    #[test]
    fn keeps_a_comment_ahead_of_a_promoted_elseif() {
        check(
            "<?php\nif ($a) {\n    return 1;\n}\n// second\nelseif ($b) {\n    echo 2;\n}",
            "<?php\nif ($a) {\n    return 1;\n}\n// second\nif ($b) {\n    echo 2;\n}",
        );
    }

    #[test]
    fn splits_an_if_whose_nested_branches_all_leave() {
        check(
            "<?php\nif ($a) {\n    if ($b) {\n        return 1;\n    } else {\n        exit(2);\n    }\n} else {\n    foo();\n}",
            "<?php\nif ($a) {\n    if ($b) {\n        return 1;\n    }\n    exit(2);\n}\nfoo();",
        );
    }

    #[test]
    fn drops_an_empty_else() {
        check(
            "<?php\nif ($a) {\n    return 1;\n} else {\n}\necho 2;",
            "<?php\nif ($a) {\n    return 1;\n}\necho 2;",
        );
    }

    #[test]
    fn keeps_an_else_after_a_body_that_falls_through() {
        let source = "<?php\nif ($a) {\n    foo();\n} else {\n    return 1;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_else_after_a_break() {
        let source = "<?php\nwhile (true) {\n    if ($a) {\n        break;\n    } else {\n        foo();\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_else_after_a_nested_if_without_else() {
        let source = "<?php\nif ($a) {\n    if ($b) {\n        return 1;\n    }\n} else {\n    return 2;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_else_holding_a_heredoc() {
        let source = "<?php\nif ($a) {\n    return 1;\n} else {\n    echo <<<EOT\n    text\n    EOT;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_else_holding_a_declaration() {
        let source = "<?php\nif ($a) {\n    return;\n} else {\n    function foo() {}\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_else_with_a_comment_on_its_closing_brace() {
        let source = "<?php\nif ($a) {\n    return 1;\n} else {\n    foo();\n    // trailing\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_single_line_if_and_else() {
        let source = "<?php\nif ($a) { return 1; } else { return 2; }";
        check(source, source);
    }

    #[test]
    fn keeps_an_alternative_syntax_if() {
        let source = "<?php\nif ($a):\n    return 1;\nelse:\n    foo();\nendif;";
        check(source, source);
    }
}
