//! Rewrites the alternative `if (...): ... endif;` syntax, with its `elseif:`
//! and `else:` branches, into curly braces. A file with inline HTML is left
//! alone: there the colon form is the template idiom.

use php_parser::ast::{Arena, Node, StmtElse, StmtIf};
use php_parser::token::{Token, TokenId};
use php_parser::visitor::walk_mut::for_each_child_mut;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk;
use rustor_base::rule::internal::tokens::{self, Trivia};

/// Converts alternative-syntax if chains to braces. The `}` closing a branch
/// takes over the line break and indentation of the keyword that ended it.
pub struct AlternativeIfToBracket;

impl Rule for AlternativeIfToBracket {
    fn name(&self) -> &'static str {
        "alternative-if-to-bracket"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut has_inline_html = false;
        nodewalk::inspect(root, &mut |node| {
            has_inline_html |= matches!(node, Node::StmtInlineHtml(_));
            !has_inline_html
        });
        if has_inline_html {
            return false;
        }
        convert_innermost_first(context.arena, root)
    }
}

/// Converts nested ifs before the ones holding them, so an outer else can fold
/// a converted sole if into `else if`. Tells whether any if was converted.
fn convert_innermost_first<'a>(arena: &'a Arena, node: &mut Node<'a>) -> bool {
    let mut changed = false;
    for_each_child_mut(node, &mut |child| changed |= convert_innermost_first(arena, child));
    if let Node::StmtIf(if_statement) = node
        && if_statement.colon_tkn.is_some()
    {
        changed |= convert(arena, if_statement);
    }
    changed
}

fn convert<'a>(arena: &'a Arena, if_statement: &mut StmtIf<'a>) -> bool {
    let Some(closer_trivia) = closer_trivia(if_statement) else {
        return false;
    };
    let semicolon = if_statement.semi_colon_tkn;
    if semicolon.is_some_and(has_comment) {
        return false;
    }

    let mut closers = closer_trivia.into_iter();
    brace(arena, &mut if_statement.stmt, closers.next().flatten());
    if_statement.colon_tkn = None;
    for else_if in if_statement.else_if.iter_mut().flatten() {
        if let Node::StmtElseIf(else_if) = else_if {
            else_if.else_if_tkn = else_if.else_if_tkn.map(|token| spaced(arena, token));
            brace(arena, &mut else_if.stmt, closers.next().flatten());
            else_if.colon_tkn = None;
        }
    }
    if let Some(Node::StmtElse(else_statement)) = if_statement.r#else.as_mut() {
        else_statement.else_tkn = else_statement.else_tkn.map(|token| spaced(arena, token));
        brace(arena, &mut else_statement.stmt, closers.next().flatten());
        else_statement.colon_tkn = None;
        fold_else_if(arena, else_statement);
    }

    if_statement.end_if_tkn = None;
    if_statement.semi_colon_tkn = None;
    // a closing tag glued to the semicolon stays behind the brace
    if let Some(semicolon) = semicolon {
        let value = semicolon.value.unwrap_or_default();
        let rest = value.strip_prefix(b";").unwrap_or(value);
        if !rest.is_empty() {
            if_statement.semi_colon_tkn = Some(arena.alloc(Token {
                id: semicolon.id,
                value: Some(rest),
                position: None,
                free_floating: semicolon.free_floating,
            }));
        }
    }
    true
}

/// The trivia of the keyword ending each branch, in branch order, or none when
/// the chain is not wholly in the alternative syntax or a colon carries a comment.
fn closer_trivia<'a>(if_statement: &StmtIf<'a>) -> Option<Vec<Trivia<'a>>> {
    let end_if = if_statement.end_if_tkn?;
    let mut colons = vec![if_statement.colon_tkn];
    let mut bodies = vec![if_statement.stmt.as_ref()];
    let mut closers = Vec::new();
    for else_if in if_statement.else_if.iter().flatten() {
        let Node::StmtElseIf(else_if) = else_if else {
            return None;
        };
        else_if.colon_tkn?;
        closers.push(else_if.else_if_tkn?);
        colons.push(else_if.colon_tkn);
        bodies.push(else_if.stmt.as_ref());
    }
    if let Some(else_node) = if_statement.r#else.as_ref() {
        let Node::StmtElse(else_statement) = else_node else {
            return None;
        };
        else_statement.colon_tkn?;
        closers.push(else_statement.else_tkn?);
        colons.push(else_statement.colon_tkn);
        bodies.push(else_statement.stmt.as_ref());
    }
    closers.push(end_if);

    for body in bodies {
        let Some(Node::StmtStmtList(body)) = body else {
            return None;
        };
        if body.open_curly_bracket_tkn.is_some() || body.close_curly_bracket_tkn.is_some() {
            return None;
        }
    }
    if colons.into_iter().flatten().any(has_comment) {
        return None;
    }
    Some(closers.into_iter().map(|closer| closer.free_floating).collect())
}

/// Puts braces around a branch body, the closing one taking the trivia of the
/// keyword that ended the branch.
fn brace<'a>(arena: &'a Arena, body: &mut Option<Node<'a>>, closer_trivia: Trivia<'a>) {
    let Some(Node::StmtStmtList(body)) = body.as_mut() else {
        return;
    };
    body.open_curly_bracket_tkn = Some(tokens::with_trivia(
        arena,
        tokens::char_token(arena, b'{'),
        tokens::whitespace(arena, " "),
    ));
    body.close_curly_bracket_tkn = Some(tokens::with_trivia(
        arena,
        tokens::char_token(arena, b'}'),
        closer_trivia,
    ));
}

/// Turns `else { if (...) {...} }` into `else if (...) {...}` when the braced
/// if is the else body's only statement, moving it one level out.
fn fold_else_if<'a>(arena: &'a Arena, else_statement: &mut StmtElse<'a>) {
    let Some(Node::StmtStmtList(body)) = else_statement.stmt.as_mut() else {
        return;
    };
    let Some(close) = body.close_curly_bracket_tkn else {
        return;
    };
    if has_comment(close) {
        return;
    }
    let Some(statements) = body.stmts.as_mut() else {
        return;
    };
    let [Node::StmtIf(inner_if)] = statements.as_slice() else {
        return;
    };
    if inner_if.colon_tkn.is_some() || inner_if.if_tkn.is_some_and(has_comment) {
        return;
    }
    let Some(mut inner) = statements.pop() else {
        return;
    };
    // an if sharing the else's line has no indentation to move
    let inner_indent = nodewalk::indentation(&inner);
    if inner_indent.is_empty() {
        statements.push(inner);
        return;
    }
    nodewalk::reindent(arena, &mut inner, &inner_indent, &closing_indentation(close));
    if let Node::StmtIf(inner_if) = &mut inner {
        inner_if.if_tkn = inner_if.if_tkn.map(|token| spaced(arena, token));
    }
    else_statement.stmt = Some(inner);
}

/// The indentation of the line a token starts.
fn closing_indentation(carrier: &Token<'_>) -> String {
    let mut text = Vec::new();
    for trivia in carrier.free_floating.unwrap_or_default() {
        text.extend_from_slice(trivia.bytes());
    }
    match text.iter().rposition(|&byte| byte == b'\n') {
        Some(newline) => String::from_utf8_lossy(&text[newline + 1..]).into_owned(),
        None => String::new(),
    }
}

/// The token with a single space ahead of it.
fn spaced<'a>(arena: &'a Arena, token: &Token<'a>) -> &'a Token<'a> {
    tokens::with_trivia(arena, token, tokens::whitespace(arena, " "))
}

fn has_comment(carrier: &Token<'_>) -> bool {
    carrier
        .free_floating
        .unwrap_or_default()
        .iter()
        .any(|trivia| trivia.id == TokenId::T_COMMENT || trivia.id == TokenId::T_DOC_COMMENT)
}

#[cfg(test)]
mod tests {
    use super::AlternativeIfToBracket;
    use rustor_base::testing::assert_rule;

    #[test]
    fn converts_a_simple_if() {
        assert_rule(
            &AlternativeIfToBracket,
            "<?php\nfunction simpleIf($value)\n{\n    if ($value) :\n        $result = 1;\n    endif;\n\n    return $result;\n}\n",
            "<?php\nfunction simpleIf($value)\n{\n    if ($value) {\n        $result = 1;\n    }\n\n    return $result;\n}\n",
        );
    }

    #[test]
    fn converts_an_elseif_and_else_chain() {
        assert_rule(
            &AlternativeIfToBracket,
            "<?php\nif ($a):\n\t$x = 1;\nelseif ($b):\n\t$x = 2;\nelse:\n\t$x = 3;\nendif;\n",
            "<?php\nif ($a) {\n\t$x = 1;\n} elseif ($b) {\n\t$x = 2;\n} else {\n\t$x = 3;\n}\n",
        );
    }

    #[test]
    fn converts_a_nested_if() {
        assert_rule(
            &AlternativeIfToBracket,
            "<?php\nif ($a) :\n    $x = 1;\nelse :\n    if ($b) :\n        $x = 2;\n    endif;\nendif;\n",
            "<?php\nif ($a) {\n    $x = 1;\n} else if ($b) {\n    $x = 2;\n}\n",
        );
    }

    #[test]
    fn keeps_an_else_holding_more_than_the_nested_if() {
        assert_rule(
            &AlternativeIfToBracket,
            "<?php\nif ($a) :\n    $x = 1;\nelse :\n    if ($b) :\n        $x = 2;\n    endif;\n    $y = 3;\nendif;\n",
            "<?php\nif ($a) {\n    $x = 1;\n} else {\n    if ($b) {\n        $x = 2;\n    }\n    $y = 3;\n}\n",
        );
    }

    #[test]
    fn keeps_a_comment_before_the_closing_keyword() {
        assert_rule(
            &AlternativeIfToBracket,
            "<?php\nif ($a):\n    $x = 1;\n    // done\nendif;\n",
            "<?php\nif ($a) {\n    $x = 1;\n    // done\n}\n",
        );
    }

    #[test]
    fn keeps_the_closing_tag_after_endif() {
        assert_rule(
            &AlternativeIfToBracket,
            "<?php\nif ($a):\n    $x = 1;\nendif;\n?>\n",
            "<?php\nif ($a) {\n    $x = 1;\n}\n?>\n",
        );
    }

    #[test]
    fn skips_braces() {
        let source = "<?php\nif ($a) {\n    $x = 1;\n} else {\n    $x = 3;\n}\n";
        assert_rule(&AlternativeIfToBracket, source, source);
    }

    #[test]
    fn skips_a_file_with_inline_html() {
        let source = "<?php if ($a): ?>\n<p>yes</p>\n<?php endif; ?>\n";
        assert_rule(&AlternativeIfToBracket, source, source);
    }

    #[test]
    fn skips_a_comment_before_the_colon() {
        let source = "<?php\nif ($a) /* why */ :\n    $x = 1;\nendif;\n";
        assert_rule(&AlternativeIfToBracket, source, source);
    }
}
