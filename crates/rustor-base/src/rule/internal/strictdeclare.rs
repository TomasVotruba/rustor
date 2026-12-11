//! Puts `declare(strict_types=1);` at the top of a file.

use php_parser::ast::{Arena, IntoNode, Node, Root, ScalarLnumber, StmtConstant, StmtDeclare, StmtNop, Vec};
use php_parser::token::{Token, TokenId};
use php_parser::visitor::leading::leading_token_mut;

use super::nodeutil::identifier;
use super::tokens::{self, whitespace_only};

/// Puts the declaration right after the file's opening `<?php`, below a
/// file-level block comment separated by a blank line, as PSR-12 orders the
/// header. Returns false, changing nothing, when the file does not open with
/// `<?php`. A `?>`
/// ending the file goes, as Rector's printer drops it once the file statements
/// change; keep_closing_tag_outside_namespace keeps it in a file without a
/// namespace.
pub fn add<'a>(arena: &'a Arena, file: &mut Root<'a>, keep_closing_tag_outside_namespace: bool) -> bool {
    let Some(statements) = file.stmts.as_mut() else {
        return false;
    };
    let Some(slot) = statements.first_mut().and_then(leading_token_mut) else {
        return false;
    };
    let trivia = slot.free_floating.unwrap_or_default();
    let Some(open_tag) = trivia.first() else {
        return false;
    };
    if open_tag.id != TokenId::T_OPEN_TAG || open_tag.bytes().trim_ascii() != b"<?php" {
        return false;
    }

    let mut rest: std::vec::Vec<Token<'a>> = trivia[1..]
        .iter()
        .skip_while(|item| item.id == TokenId::T_WHITESPACE)
        .copied()
        .collect();
    let header = file_header(&rest);
    if header.is_some() {
        rest = rest[2..]
            .iter()
            .skip_while(|item| item.id == TokenId::T_WHITESPACE)
            .copied()
            .collect();
    }
    let mut leading = vec![blank_line(arena)];
    leading.extend(rest);
    let leading: &'a [Token<'a>] = arena.alloc_slice_copy(&leading);
    *slot = tokens::with_trivia(arena, slot, Some(leading));

    statements.insert(0, declaration(arena, header));
    let has_namespace = statements
        .iter()
        .any(|statement| matches!(statement, Node::StmtNamespace(_)));
    if !keep_closing_tag_outside_namespace || has_namespace {
        drop_closing_tag(arena, file);
    }
    true
}

fn blank_line<'a>(arena: &'a Arena) -> Token<'a> {
    Token {
        id: TokenId::T_WHITESPACE,
        value: Some(arena.alloc_str("\n\n").as_bytes()),
        position: None,
        free_floating: None,
    }
}

/// The block comment opening the file, when a blank line follows it.
fn file_header<'a>(trivia: &[Token<'a>]) -> Option<Token<'a>> {
    let [comment, space, ..] = trivia else {
        return None;
    };
    let block = comment.id == TokenId::T_DOC_COMMENT
        || (comment.id == TokenId::T_COMMENT && comment.bytes().starts_with(b"/*"));
    let blank = space.id == TokenId::T_WHITESPACE && space.bytes().iter().filter(|&&byte| byte == b'\n').count() >= 2;
    (block && blank).then_some(*comment)
}

fn declaration<'a>(arena: &'a Arena, header: Option<Token<'a>>) -> Node<'a> {
    let open_tag = Token {
        id: TokenId::T_OPEN_TAG,
        value: Some(arena.alloc_str("<?php").as_bytes()),
        position: None,
        free_floating: None,
    };
    let mut trivia = vec![open_tag, blank_line(arena)];
    if let Some(header) = header {
        trivia.extend([header, blank_line(arena)]);
    }
    let declare_trivia: &'a [Token<'a>] = arena.alloc_slice_copy(&trivia);
    let number = tokens::token(arena, TokenId::T_LNUMBER, "1");
    let mut constants = Vec::new_in(arena);
    constants.push(
        StmtConstant {
            name: Some(identifier(arena, TokenId::T_STRING, "strict_types")),
            equal_tkn: Some(tokens::char_token(arena, b'=')),
            expr: Some(
                ScalarLnumber {
                    number_tkn: Some(number),
                    value: number.value,
                    ..Default::default()
                }
                .node(arena),
            ),
            ..Default::default()
        }
        .node(arena),
    );
    StmtDeclare {
        declare_tkn: Some(tokens::with_trivia(
            arena,
            tokens::token(arena, TokenId::T_DECLARE, "declare"),
            Some(declare_trivia),
        )),
        open_parenthesis_tkn: Some(tokens::char_token(arena, b'(')),
        consts: Some(constants),
        close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
        stmt: Some(
            StmtNop {
                semi_colon_tkn: Some(tokens::char_token(arena, b';')),
                ..Default::default()
            }
            .node(arena),
        ),
        ..Default::default()
    }
    .node(arena)
}

/// Removes a `?>` that ends the file. The tag is a statement of its own after
/// a block, and part of the semicolon token after a simple statement.
fn drop_closing_tag<'a>(arena: &'a Arena, file: &mut Root<'a>) {
    if let Some(end) = file.end_tkn
        && !whitespace_only(end.free_floating)
    {
        return;
    }
    let Some(statements) = file.stmts.as_mut() else {
        return;
    };
    let into_namespace = match statements.last() {
        Some(Node::StmtNamespace(namespace)) => {
            namespace.open_curly_bracket_tkn.is_none()
                && namespace.stmts.as_ref().is_some_and(|inner| !inner.is_empty())
        }
        _ => false,
    };
    let statements = if into_namespace {
        match statements.last_mut() {
            Some(Node::StmtNamespace(namespace)) => namespace.stmts.as_mut(),
            _ => None,
        }
    } else {
        Some(statements)
    };
    let Some(statements) = statements else {
        return;
    };

    match statements.last_mut() {
        Some(Node::StmtNop(nop)) => {
            let Some(semicolon) = nop.semi_colon_tkn else {
                return;
            };
            if !is_closing_tag(semicolon.bytes()) || !whitespace_only(semicolon.free_floating) {
                return;
            }
            statements.pop();
        }
        Some(last) => {
            let Some(semicolon) = semicolon_mut(last).and_then(|slot| slot.as_mut()) else {
                return;
            };
            let Some(rest) = semicolon.bytes().strip_prefix(b";") else {
                return;
            };
            if !is_closing_tag(rest.trim_ascii_start()) {
                return;
            }
            *semicolon = tokens::with_value(arena, semicolon, ";");
        }
        None => return,
    }
    file.end_tkn = Some(arena.alloc(Token {
        free_floating: tokens::whitespace(arena, "\n"),
        ..Default::default()
    }));
}

/// Whether the text is `?>` followed by whitespace alone.
fn is_closing_tag(text: &[u8]) -> bool {
    text.strip_prefix(b"?>").is_some_and(|rest| {
        rest.iter()
            .all(|&byte| matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0c))
    })
}

/// The slot of the semicolon token a statement ends with, if it has one.
fn semicolon_mut<'t, 'a>(statement: &'t mut Node<'a>) -> Option<&'t mut Option<&'a Token<'a>>> {
    Some(match statement {
        Node::PropertyHook(n) => &mut n.semi_colon_tkn,
        Node::StmtBreak(n) => &mut n.semi_colon_tkn,
        Node::StmtClassConstList(n) => &mut n.semi_colon_tkn,
        Node::StmtConstList(n) => &mut n.semi_colon_tkn,
        Node::StmtContinue(n) => &mut n.semi_colon_tkn,
        Node::StmtDeclare(n) => &mut n.semi_colon_tkn,
        Node::StmtDo(n) => &mut n.semi_colon_tkn,
        Node::StmtEcho(n) => &mut n.semi_colon_tkn,
        Node::StmtExpression(n) => &mut n.semi_colon_tkn,
        Node::StmtFor(n) => &mut n.semi_colon_tkn,
        Node::StmtForeach(n) => &mut n.semi_colon_tkn,
        Node::StmtGlobal(n) => &mut n.semi_colon_tkn,
        Node::StmtGoto(n) => &mut n.semi_colon_tkn,
        Node::StmtHaltCompiler(n) => &mut n.semi_colon_tkn,
        Node::StmtIf(n) => &mut n.semi_colon_tkn,
        Node::StmtEnumCase(n) => &mut n.semi_colon_tkn,
        Node::StmtNamespace(n) => &mut n.semi_colon_tkn,
        Node::StmtNop(n) => &mut n.semi_colon_tkn,
        Node::StmtPropertyList(n) => &mut n.semi_colon_tkn,
        Node::StmtReturn(n) => &mut n.semi_colon_tkn,
        Node::StmtStatic(n) => &mut n.semi_colon_tkn,
        Node::StmtSwitch(n) => &mut n.semi_colon_tkn,
        Node::StmtThrow(n) => &mut n.semi_colon_tkn,
        Node::StmtTraitUse(n) => &mut n.semi_colon_tkn,
        Node::StmtTraitUseAlias(n) => &mut n.semi_colon_tkn,
        Node::StmtTraitUsePrecedence(n) => &mut n.semi_colon_tkn,
        Node::StmtUnset(n) => &mut n.semi_colon_tkn,
        Node::StmtUseList(n) => &mut n.semi_colon_tkn,
        Node::StmtGroupUseList(n) => &mut n.semi_colon_tkn,
        Node::StmtWhile(n) => &mut n.semi_colon_tkn,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use php_parser::ast::Node;

    use super::add;
    use crate::testing::{print, with_root};

    fn check(source: &str, keep: bool, expected: &str, added: bool) {
        with_root(source, |arena, root| {
            let Node::Root(file) = root else {
                panic!("root node");
            };
            assert_eq!(add(arena, file, keep), added, "{source:?}");
            assert_eq!(print(root), expected, "{source:?}");
        });
    }

    #[test]
    fn declares_after_the_open_tag() {
        check(
            "<?php\n\n$x = 1;\n",
            false,
            "<?php\n\ndeclare(strict_types=1);\n\n$x = 1;\n",
            true,
        );
    }

    #[test]
    fn drops_a_closing_tag() {
        check(
            "<?php\n$x = 1;\n?>\n",
            false,
            "<?php\n\ndeclare(strict_types=1);\n\n$x = 1;\n",
            true,
        );
    }

    #[test]
    fn keeps_a_closing_tag_outside_a_namespace_when_asked() {
        check(
            "<?php\n$x = 1;\n?>\n",
            true,
            "<?php\n\ndeclare(strict_types=1);\n\n$x = 1;\n?>\n",
            true,
        );
    }

    #[test]
    fn drops_a_closing_tag_in_a_namespace_even_when_asked_to_keep() {
        check(
            "<?php\nnamespace App;\n$x = 1;\n?>\n",
            true,
            "<?php\n\ndeclare(strict_types=1);\n\nnamespace App;\n$x = 1;\n",
            true,
        );
    }

    #[test]
    fn declares_below_a_file_docblock() {
        check(
            "<?php\n\n/**\n * Copyright (c) LycheeOrg.\n */\n\nnamespace App;\n",
            false,
            "<?php\n\n/**\n * Copyright (c) LycheeOrg.\n */\n\ndeclare(strict_types=1);\n\nnamespace App;\n",
            true,
        );
    }

    #[test]
    fn declares_below_a_file_block_comment() {
        check(
            "<?php\n/* license */\n\n$x = 1;\n",
            false,
            "<?php\n\n/* license */\n\ndeclare(strict_types=1);\n\n$x = 1;\n",
            true,
        );
    }

    #[test]
    fn declares_above_a_docblock_attached_to_the_first_statement() {
        check(
            "<?php\n/** @var int $x */\n$x = 1;\n",
            false,
            "<?php\n\ndeclare(strict_types=1);\n\n/** @var int $x */\n$x = 1;\n",
            true,
        );
    }

    #[test]
    fn skips_a_short_open_tag() {
        check("<?= 1 ?>\n", false, "<?= 1 ?>\n", false);
    }
}
