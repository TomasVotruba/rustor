//! Wraps the braceless body of an if, elseif or else in curly brackets:
//! `if ($value) return 1;` becomes `if ($value) {\n    return 1;\n}`.
//! Alternative syntax, an empty `;` body, an `else if` and files with inline
//! HTML are left alone, as is a body whose surrounding comments would end up
//! on the wrong side of a bracket.

use std::collections::HashMap;

use php_parser::ast::{Arena, IntoNode, Node, StmtIf, StmtStmtList, Vec};
use php_parser::position::Position;
use php_parser::token::{Token, TokenId};
use php_parser::visitor::walk_mut::walk_mut;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::{for_each_token, inspect, leading_token, reindent, set_leading_trivia};
use rustor_base::rule::internal::tokens::{self, whitespace_only};

/// For each token, keyed by its source position, whether the token after it
/// carries a comment on the same line.
type SameLineComments = HashMap<(i32, i32), bool>;

/// Completes missing if/elseif/else brackets.
pub struct CompleteMissingIfElseBracket;

impl Rule for CompleteMissingIfElseBracket {
    fn name(&self) -> &'static str {
        "complete-missing-if-else-bracket"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if contains_inline_html(root) {
            return false;
        }
        let mut all_tokens = std::vec::Vec::new();
        for_each_token(root, &mut |token| all_tokens.push(token));
        let comments: SameLineComments = all_tokens
            .windows(2)
            .filter_map(|pair| Some((key(pair[0].position?), has_same_line_comment(pair[1]))))
            .collect();

        let mut changed = false;
        walk_mut(root, &mut |node| {
            if let Node::StmtIf(if_node) = node {
                changed |= complete_if(context.arena, if_node, &comments);
            }
        });
        changed
    }
}

fn complete_if<'a>(arena: &'a Arena, if_node: &mut StmtIf<'a>, comments: &SameLineComments) -> bool {
    if if_node.colon_tkn.is_some() {
        return false;
    }
    let Some(indent) = line_indentation(if_node.if_tkn) else {
        return false;
    };

    let mut changed = false;
    if wrap_body(
        arena,
        &mut if_node.stmt,
        Some(&mut if_node.open_parenthesis_tkn),
        Some(&mut if_node.close_parenthesis_tkn),
        &indent,
        comments,
    ) {
        changed = true;
        // the reprinted if joins every following branch onto its closing bracket
        for else_if in if_node.else_if.iter_mut().flatten() {
            if let Node::StmtElseIf(else_if) = else_if {
                join_onto_bracket(arena, &mut else_if.else_if_tkn);
            }
        }
        if let Some(Node::StmtElse(else_node)) = &mut if_node.r#else {
            join_onto_bracket(arena, &mut else_node.else_tkn);
        }
    }

    for else_if in if_node.else_if.iter_mut().flatten() {
        if let Node::StmtElseIf(else_if) = else_if
            && else_if.colon_tkn.is_none()
        {
            changed |= wrap_body(
                arena,
                &mut else_if.stmt,
                Some(&mut else_if.open_parenthesis_tkn),
                Some(&mut else_if.close_parenthesis_tkn),
                &indent,
                comments,
            );
        }
    }

    let Some(Node::StmtElse(else_node)) = &mut if_node.r#else else {
        return changed;
    };
    if else_node.colon_tkn.is_some() {
        return changed;
    }
    // `else if` reads as one branch, so it keeps its shape
    if matches!(else_node.stmt, Some(Node::StmtIf(_))) {
        return changed;
    }
    changed | wrap_body(arena, &mut else_node.stmt, None, None, &indent, comments)
}

/// Puts a braceless branch body into a bracketed statement list, one level
/// deeper than the if it belongs to.
fn wrap_body<'a>(
    arena: &'a Arena,
    body: &mut Option<Node<'a>>,
    open_parenthesis: Option<&mut Option<&'a Token<'a>>>,
    close_parenthesis: Option<&mut Option<&'a Token<'a>>>,
    indent: &str,
    comments: &SameLineComments,
) -> bool {
    let Some(statement) = body.as_ref() else {
        return false;
    };
    if matches!(
        statement,
        Node::StmtStmtList(_) | Node::StmtNop(_) | Node::StmtInlineHtml(_)
    ) {
        return false;
    }

    let leading = leading_token(statement);
    let mut trailing = None;
    for_each_token(statement, &mut |token| trailing = Some(token));
    let (Some(leading), Some(trailing)) = (leading, trailing) else {
        return false;
    };
    if trailing.bytes().starts_with(b"?>") {
        return false;
    }
    let parenthesis_whitespace_only =
        |parenthesis: &Option<&mut Option<&'a Token<'a>>>| match parenthesis.as_deref().copied().flatten() {
            Some(token) => whitespace_only(token.free_floating),
            None => true,
        };
    if !whitespace_only(leading.free_floating)
        || !parenthesis_whitespace_only(&close_parenthesis)
        || !parenthesis_whitespace_only(&open_parenthesis)
    {
        return false;
    }
    // a comment trailing the body on its line would land after the new bracket
    if trailing
        .position
        .is_some_and(|position| comments.get(&key(position)) == Some(&true))
    {
        return false;
    }

    let inner_indent = format!("{indent}{}", indent_unit(indent));
    let statement_indent = line_indentation(Some(leading));
    let Some(mut statement) = body.take() else {
        return false;
    };
    reindent(
        arena,
        &mut statement,
        statement_indent.as_deref().unwrap_or(indent),
        &inner_indent,
    );
    set_leading_trivia(
        arena,
        &mut statement,
        tokens::whitespace(arena, &format!("\n{inner_indent}")),
    );

    if let Some(Some(token)) = open_parenthesis {
        *token = tokens::with_trivia(arena, token, tokens::whitespace(arena, " "));
    }
    if let Some(Some(token)) = close_parenthesis {
        *token = tokens::with_trivia(arena, token, None);
    }

    let mut statements = Vec::new_in(arena);
    statements.push(statement);
    *body = Some(
        StmtStmtList {
            open_curly_bracket_tkn: Some(tokens::with_trivia(
                arena,
                tokens::char_token(arena, b'{'),
                tokens::whitespace(arena, " "),
            )),
            stmts: Some(statements),
            close_curly_bracket_tkn: Some(tokens::with_trivia(
                arena,
                tokens::char_token(arena, b'}'),
                tokens::whitespace(arena, &format!("\n{indent}")),
            )),
            ..Default::default()
        }
        .node(arena),
    );
    true
}

/// Puts a branch keyword right after the previous closing bracket, the way a
/// reprinted if lays it out.
fn join_onto_bracket<'a>(arena: &'a Arena, keyword: &mut Option<&'a Token<'a>>) {
    if let Some(token) = keyword
        && whitespace_only(token.free_floating)
    {
        *token = tokens::with_trivia(arena, token, tokens::whitespace(arena, " "));
    }
}

/// The indentation of the line a token opens, or none when the token does not
/// start its line.
fn line_indentation(carrier: Option<&Token<'_>>) -> Option<String> {
    let carrier = carrier?;
    let mut text = std::vec::Vec::new();
    for trivia in carrier.free_floating.unwrap_or_default() {
        text.extend_from_slice(trivia.bytes());
    }
    let newline = text.iter().rposition(|&byte| byte == b'\n')?;
    let indent = &text[newline + 1..];
    if !indent.iter().all(|&byte| byte == b' ' || byte == b'\t') {
        return None;
    }
    Some(String::from_utf8_lossy(indent).into_owned())
}

fn key(position: Position) -> (i32, i32) {
    (position.start_pos, position.end_pos)
}

fn indent_unit(indent: &str) -> &'static str {
    if indent.contains('\t') { "\t" } else { "    " }
}

fn has_same_line_comment(carrier: &Token<'_>) -> bool {
    for trivia in carrier.free_floating.unwrap_or_default() {
        if trivia.id != TokenId::T_WHITESPACE {
            return true;
        }
        if trivia.bytes().contains(&b'\n') {
            return false;
        }
    }
    false
}

fn contains_inline_html(root: &Node<'_>) -> bool {
    let mut found = false;
    inspect(root, &mut |node| {
        found |= matches!(node, Node::StmtInlineHtml(_));
        !found
    });
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn wraps_a_braceless_if_body() {
        assert_rule(
            &CompleteMissingIfElseBracket,
            "<?php\nfunction run($value)\n{\n    if ($value)\n        return 1;\n}",
            "<?php\nfunction run($value)\n{\n    if ($value) {\n        return 1;\n    }\n}",
        );
    }

    #[test]
    fn wraps_every_branch_and_joins_them_onto_the_brackets() {
        assert_rule(
            &CompleteMissingIfElseBracket,
            "<?php\nif ($value)\n    return 1;\nelseif ($other)\n    return 2;\nelse\n    return 3;",
            "<?php\nif ($value) {\n    return 1;\n} elseif ($other) {\n    return 2;\n} else {\n    return 3;\n}",
        );
    }

    #[test]
    fn wraps_a_braceless_else_after_a_braced_if() {
        assert_rule(
            &CompleteMissingIfElseBracket,
            "<?php\nif ($value) {\n    return 1;\n} else\n    return 2;",
            "<?php\nif ($value) {\n    return 1;\n} else {\n    return 2;\n}",
        );
    }

    #[test]
    fn moves_a_body_on_the_condition_line_onto_its_own_line() {
        assert_rule(
            &CompleteMissingIfElseBracket,
            "<?php\nif ($value) return 1;",
            "<?php\nif ($value) {\n    return 1;\n}",
        );
    }

    #[test]
    fn reindents_a_multi_line_body() {
        assert_rule(
            &CompleteMissingIfElseBracket,
            "<?php\nif ($value)\n    foo(\n        1\n    );",
            "<?php\nif ($value) {\n    foo(\n        1\n    );\n}",
        );
    }

    #[test]
    fn keeps_a_braced_if() {
        let source = "<?php\nif ($value) {\n    return 1;\n}";
        assert_rule(&CompleteMissingIfElseBracket, source, source);
    }

    #[test]
    fn keeps_alternative_syntax() {
        let source = "<?php\nif ($value):\n    return 1;\nendif;";
        assert_rule(&CompleteMissingIfElseBracket, source, source);
    }

    #[test]
    fn keeps_an_empty_body() {
        let source = "<?php\nif ($value);\necho 1;";
        assert_rule(&CompleteMissingIfElseBracket, source, source);
    }

    #[test]
    fn keeps_else_if() {
        let source = "<?php\nif ($value) {\n    return 1;\n} else if ($other) {\n    return 2;\n}";
        assert_rule(&CompleteMissingIfElseBracket, source, source);
    }

    #[test]
    fn keeps_a_body_followed_by_a_comment_on_its_line() {
        let source = "<?php\nif ($value)\n    return 1; // done\necho 2;";
        assert_rule(&CompleteMissingIfElseBracket, source, source);
    }

    #[test]
    fn keeps_a_file_with_inline_html() {
        let source = "<?php if ($value) echo 1; ?>\n<div></div>";
        assert_rule(&CompleteMissingIfElseBracket, source, source);
    }
}
