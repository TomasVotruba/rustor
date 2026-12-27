//! Visits every comment of a tree, wherever it hangs, and lets an editor
//! rewrite or remove it.

use php_parser::ast::{Arena, Node};
use php_parser::token::{Token, TokenId};

use super::nodewalk;
use super::tokens;

/// What the editor does with one comment.
pub enum Edit {
    Keep,
    Rewrite(String),
    /// Drops the comment with one adjoining whitespace, so no blank line stays.
    Remove,
    /// Like `Remove`, and drops a `//` comment trailing a line of code too.
    RemoveTrailing,
}

/// Offers every `//`, `/* */` and `/** */` comment under root to the editor.
/// Comments that are not valid UTF-8 are left alone.
pub fn edit<'a>(arena: &'a Arena, root: &mut Node<'a>, editor: &mut dyn FnMut(&str) -> Edit) {
    edit_with_id(arena, root, &mut |_, comment| editor(comment));
}

/// Like [`edit`], telling the editor whether a comment is a doc comment.
pub fn edit_with_id<'a>(arena: &'a Arena, root: &mut Node<'a>, editor: &mut dyn FnMut(TokenId, &str) -> Edit) {
    nodewalk::for_each_token_mut(root, &mut |slot| {
        let Some(trivia) = slot.free_floating else {
            return;
        };
        if let Some(edited) = edit_comments(arena, trivia, editor) {
            *slot = tokens::with_trivia(arena, slot, Some(edited));
        }
    });
}

/// The trivia with the editor's changes, or none when nothing changed. A `//`
/// comment ends in its own newline, so it is removed only when it sits on its
/// own line, trimming the indent ahead of it; a block comment goes with one
/// adjoining whitespace.
fn edit_comments<'a>(
    arena: &'a Arena,
    trivia: &'a [Token<'a>],
    editor: &mut dyn FnMut(TokenId, &str) -> Edit,
) -> Option<&'a [Token<'a>]> {
    let mut edited: std::vec::Vec<Token<'a>> = trivia.to_vec();
    let mut changed = false;
    let mut removed = std::vec::Vec::new();
    for (index, floating) in trivia.iter().enumerate() {
        if floating.id != TokenId::T_COMMENT && floating.id != TokenId::T_DOC_COMMENT {
            continue;
        }
        let Ok(text) = std::str::from_utf8(floating.value.unwrap_or_default()) else {
            continue;
        };
        match editor(floating.id, text) {
            Edit::Keep => {}
            Edit::Rewrite(value) => {
                let value: &'a str = arena.alloc_str(&value);
                edited[index].value = Some(value.as_bytes());
                changed = true;
            }
            Edit::Remove => removed.push((index, false)),
            Edit::RemoveTrailing => removed.push((index, true)),
        }
    }

    let mut skip = vec![false; trivia.len()];
    for &(index, trailing) in &removed {
        if trivia[index].value.unwrap_or_default().ends_with(b"\n") {
            if trailing && trails_code(&trivia[..index]) {
                edited[index].value = Some(line_ending(trivia[index].value.unwrap_or_default()));
                if index > 0 && trivia[index - 1].id == TokenId::T_WHITESPACE {
                    skip[index - 1] = true;
                }
                changed = true;
            } else if index > 0
                && trivia[index - 1].id == TokenId::T_WHITESPACE
                && let Some(trimmed) = trim_trailing_indent(edited[index - 1].value.unwrap_or_default())
            {
                edited[index - 1].value = Some(trimmed);
                skip[index] = true;
                changed = true;
            }
            continue;
        }

        skip[index] = true;
        changed = true;
        if index + 1 < trivia.len() && trivia[index + 1].id == TokenId::T_WHITESPACE {
            skip[index + 1] = true;
        } else if index > 0 && trivia[index - 1].id == TokenId::T_WHITESPACE {
            skip[index - 1] = true;
        }
    }

    if !changed {
        return None;
    }
    let pruned: std::vec::Vec<Token<'a>> = edited
        .into_iter()
        .zip(skip)
        .filter_map(|(floating, skipped)| (!skipped).then_some(floating))
        .collect();
    Some(arena.alloc_slice_copy(&pruned))
}

/// Whether a comment after this trivia shares its line with the code before it.
fn trails_code(before: &[Token<'_>]) -> bool {
    before
        .iter()
        .all(|floating| floating.id == TokenId::T_WHITESPACE && !floating.value.unwrap_or_default().contains(&b'\n'))
}

/// The newline a `//` comment ends in, `\r\n` kept.
fn line_ending(comment: &[u8]) -> &[u8] {
    let length = if comment.ends_with(b"\r\n") { 2 } else { 1 };
    &comment[comment.len() - length..]
}

/// The whitespace cut after its last newline, or none when it holds no newline,
/// which marks a comment trailing a line of code.
fn trim_trailing_indent(whitespace: &[u8]) -> Option<&[u8]> {
    let last_newline = whitespace.iter().rposition(|&character| character == b'\n')?;
    Some(&whitespace[..=last_newline])
}

#[cfg(test)]
mod tests {
    use super::{Edit, edit};
    use crate::testing::{print, with_root};

    fn assert_edit(source: &str, editor: &mut dyn FnMut(&str) -> Edit, expected: &str) {
        let actual = with_root(source, |arena, root| {
            edit(arena, root, editor);
            print(root)
        });
        assert_eq!(actual, expected);
    }

    fn promote_block(comment: &str) -> Edit {
        match comment.strip_prefix("/*") {
            Some(rest) if !comment.starts_with("/**") => Edit::Rewrite(format!("/**{rest}")),
            _ => Edit::Keep,
        }
    }

    fn remove_marked(comment: &str) -> Edit {
        if comment.contains("drop me") {
            Edit::Remove
        } else {
            Edit::Keep
        }
    }

    #[test]
    fn rewrites_a_comment_in_place() {
        assert_edit(
            "<?php\n/* @var Foo $x */\n$x = 1;",
            &mut promote_block,
            "<?php\n/** @var Foo $x */\n$x = 1;",
        );
    }

    #[test]
    fn removes_a_standalone_line_comment_without_pulling_the_next_line_up() {
        assert_edit(
            "<?php\nclass A\n{\n    // drop me\n    public $x = 1;\n}",
            &mut remove_marked,
            "<?php\nclass A\n{\n    public $x = 1;\n}",
        );
    }

    #[test]
    fn keeps_a_line_comment_trailing_a_statement() {
        assert_edit(
            "<?php\n$x = 1; // drop me\n$y = 2;",
            &mut remove_marked,
            "<?php\n$x = 1; // drop me\n$y = 2;",
        );
    }

    #[test]
    fn removes_a_trailing_line_comment_when_asked_to() {
        assert_edit(
            "<?php\n$x = 1; // drop me\n// drop me\n$y = 2;\n    // drop me\n$z = 3;",
            &mut |_| Edit::RemoveTrailing,
            "<?php\n$x = 1;\n// drop me\n$y = 2;\n$z = 3;",
        );
    }

    #[test]
    fn removes_a_block_comment_with_its_blank_line() {
        assert_edit(
            "<?php\nclass A\n{\n    /* drop me */\n    public $x = 1;\n}",
            &mut remove_marked,
            "<?php\nclass A\n{\n    public $x = 1;\n}",
        );
    }
}
