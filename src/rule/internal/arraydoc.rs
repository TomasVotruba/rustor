//! Writing the array type of a `@param`, `@return` or `@var` tag into a docblock, as Rector's
//! PhpDocTypeChanger does.

use php_parser::ast::Arena;
use php_parser::token::{Token, TokenId};

use super::docblock::{self, TagLine};
use super::nodeutil::text;
use super::tokens;

fn find_tag(comment: &str, tag_name: &str, variable: &str) -> (Option<usize>, TagLine, usize) {
    let (mut index, mut found, mut count) = (None, TagLine::default(), 0);
    for (line_index, line) in comment.split('\n').enumerate() {
        let Some(tag) = docblock::parse_tag_line(line) else {
            continue;
        };
        if tag.name != tag_name {
            continue;
        }
        if tag_name == "@param" && tag.variable_name() != variable {
            continue;
        }
        index = Some(line_index);
        found = tag;
        count += 1;
    }
    (index, found, count)
}

/// Writes the type into the matching tag of the carrier's docblock, replacing the type of the tag there
/// or appending a new tag; a missing docblock is created. Reports false when nothing changes: the tag
/// repeats, already holds the type, or the docblock's layout gives no safe place for it.
pub fn set_tag_type<'a>(
    arena: &'a Arena,
    carrier: Option<&mut &'a Token<'a>>,
    tag_name: &str,
    variable: &str,
    type_text: &str,
) -> bool {
    let Some(carrier) = carrier else {
        return false;
    };
    let mut new_tag = format!("{tag_name} {type_text}");
    if tag_name == "@param" {
        new_tag.push(' ');
        new_tag.push_str(variable);
    }

    let Some((doc_index, comment)) = docblock::doc_comment(Some(carrier)) else {
        return create_docblock(arena, carrier, &new_tag);
    };
    let free_floating = carrier.free_floating.unwrap_or_default();

    let mut lines: Vec<String> = comment.split('\n').map(str::to_string).collect();
    let (line_index, tag, count) = find_tag(comment, tag_name, variable);
    if count > 1 {
        return false;
    }
    if let Some(line_index) = line_index {
        if tag.r#type == type_text {
            return false;
        }
        let Some(line) = replace_tag_type(&lines[line_index], tag_name, &tag, type_text) else {
            return false;
        };
        lines[line_index] = line;
        write_comment(arena, carrier, doc_index, &lines.join("\n"));
        return true;
    }

    if lines.len() == 1 {
        let indent = indent_before(free_floating, doc_index)
            .or_else(|| indent_before(free_floating, free_floating.len()))
            .unwrap_or_default();
        let trimmed = comment.trim();
        let trimmed = trimmed.strip_prefix("/**").unwrap_or(trimmed);
        let content = trimmed.strip_suffix("*/").unwrap_or(trimmed).trim();
        let mut new_lines = vec!["/**".to_string()];
        if !content.is_empty() {
            new_lines.push(format!("{indent} * {content}"));
        }
        new_lines.push(format!("{indent} * {new_tag}"));
        new_lines.push(format!("{indent} */"));
        write_comment(arena, carrier, doc_index, &new_lines.join("\n"));
        return true;
    }

    let Some(closer) = lines.pop() else {
        return false;
    };
    if closer.trim() != "*/" {
        return false;
    }
    let prefix = closer.find("*/").map_or("", |index| &closer[..index]);
    lines.push(format!("{prefix}* {new_tag}"));
    lines.push(closer.clone());
    write_comment(arena, carrier, doc_index, &lines.join("\n"));
    true
}

fn write_comment<'a>(arena: &'a Arena, carrier: &mut &'a Token<'a>, doc_index: usize, value: &str) {
    let mut trivia = carrier.free_floating.unwrap_or_default().to_vec();
    trivia[doc_index] = *tokens::with_value(arena, &trivia[doc_index], value);
    *carrier = tokens::with_trivia(arena, carrier, Some(arena.alloc_slice_copy(&trivia)));
}

/// Puts the new type in place of the tag's old one, keeping the rest of the line. A typeless
/// `@param $name` gains the type ahead of its variable, a bare tag after its name.
fn replace_tag_type(line: &str, tag_name: &str, tag: &TagLine, type_text: &str) -> Option<String> {
    let tag_end = line.find(tag_name)? + tag_name.len();
    let (head, rest) = line.split_at(tag_end);
    if !tag.r#type.is_empty() {
        let type_index = rest.find(tag.r#type.as_str())?;
        let after = &rest[type_index + tag.r#type.len()..];
        return Some(format!("{head}{}{type_text}{after}", &rest[..type_index]));
    }
    if !tag.variable.is_empty() {
        let variable_index = rest.find(tag.variable.as_str())?;
        return Some(format!(
            "{head}{}{type_text} {}",
            &rest[..variable_index],
            &rest[variable_index..]
        ));
    }
    if !rest.trim().is_empty() {
        return None;
    }
    Some(format!("{head} {type_text}"))
}

/// Puts a one-tag docblock ahead of the carrier, on its own line at the carrier's indentation.
fn create_docblock<'a>(arena: &'a Arena, carrier: &mut &'a Token<'a>, new_tag: &str) -> bool {
    let free_floating = carrier.free_floating.unwrap_or_default();
    if !starts_line(free_floating) {
        return false;
    }
    let indent = match free_floating.last() {
        Some(last) if last.id == TokenId::T_WHITESPACE => {
            let whitespace = text(last.value);
            whitespace.rsplit_once('\n').map_or(whitespace, |(_, indent)| indent)
        }
        _ => "",
    };
    let mut trivia = free_floating.to_vec();
    let comment = format!("/**\n{indent} * {new_tag}\n{indent} */");
    trivia.push(*tokens::token(arena, TokenId::T_DOC_COMMENT, &comment));
    trivia.push(*tokens::token(arena, TokenId::T_WHITESPACE, &format!("\n{indent}")));
    *carrier = tokens::with_trivia(arena, carrier, Some(arena.alloc_slice_copy(&trivia)));
    true
}

/// Whether the carrier opens its line - after a newline or a line comment - or follows nothing but the
/// open tag and whitespace, so a new docblock fits right ahead of it.
fn starts_line(free_floating: &[Token<'_>]) -> bool {
    let Some(last) = free_floating.last() else {
        return false;
    };
    let only_open_tag = free_floating
        .iter()
        .all(|each| matches!(each.id, TokenId::T_WHITESPACE | TokenId::T_OPEN_TAG));
    if only_open_tag {
        return true;
    }
    if last.id != TokenId::T_WHITESPACE {
        return false;
    }
    if text(last.value).contains('\n') {
        return true;
    }
    free_floating.len() >= 2 && {
        let previous = &free_floating[free_floating.len() - 2];
        previous.id == TokenId::T_COMMENT && text(previous.value).ends_with('\n')
    }
}

/// The indentation of the line the token at index starts, read from the whitespace right before it.
fn indent_before<'a>(free_floating: &[Token<'a>], index: usize) -> Option<&'a str> {
    let previous = free_floating.get(index.checked_sub(1)?)?;
    if previous.id != TokenId::T_WHITESPACE {
        return None;
    }
    let whitespace = text(previous.value);
    whitespace.rsplit_once('\n').map(|(_, indent)| indent)
}

#[cfg(test)]
mod tests {
    use php_parser::ast::Node;

    use super::*;
    use crate::testing::{print, with_root};

    fn source(before: &str) -> String {
        format!("<?php\nclass SomeClass\n{{\n    {before}public function run()\n    {{\n    }}\n}}")
    }

    /// Runs set_tag_type on the method of the source, returning whether it wrote and the printed tree.
    fn set_on_method(before: &str, tag_name: &str, variable: &str, type_text: &str) -> (bool, String) {
        with_root(&source(before), |arena, root| {
            let Node::Root(file) = root else {
                panic!("root node");
            };
            let Some([Node::StmtClass(class), ..]) = file.stmts.as_deref_mut() else {
                panic!("class");
            };
            let Some([Node::StmtClassMethod(method), ..]) = class.stmts.as_deref_mut() else {
                panic!("method");
            };
            let carrier = docblock::method_leading_token_mut(method);
            let written = set_tag_type(arena, carrier, tag_name, variable, type_text);
            (written, print(root))
        })
    }

    #[test]
    fn set_tag_type_return() {
        let cases = [
            ("creates a docblock", "", "/**\n     * @return int[]\n     */\n    "),
            (
                "creates a docblock after a line comment",
                "// note\n    ",
                "// note\n    /**\n     * @return int[]\n     */\n    ",
            ),
            (
                "appends to a docblock",
                "/**\n     * Text\n     */\n    ",
                "/**\n     * Text\n     * @return int[]\n     */\n    ",
            ),
            (
                "expands a single-line docblock",
                "/** Text */\n    ",
                "/**\n     * Text\n     * @return int[]\n     */\n    ",
            ),
            (
                "replaces the type and keeps the description",
                "/**\n     * @return array the items\n     */\n    ",
                "/**\n     * @return int[] the items\n     */\n    ",
            ),
            (
                "types a bare tag",
                "/**\n     * @return\n     */\n    ",
                "/**\n     * @return int[]\n     */\n    ",
            ),
        ];
        for (name, before, expected) in cases {
            let (written, actual) = set_on_method(before, "@return", "", "int[]");
            assert!(written, "{name}: expected the tag to be written");
            assert_eq!(actual, source(expected), "{name}");
        }
    }

    #[test]
    fn set_tag_type_param() {
        let (written, actual) = set_on_method("", "@param", "$items", "string[]");
        assert!(written);
        assert_eq!(actual, source("/**\n     * @param string[] $items\n     */\n    "));
    }

    #[test]
    fn set_tag_type_types_typeless_param() {
        let before = "/**\n     * @param $items the items\n     */\n    ";
        let (written, actual) = set_on_method(before, "@param", "$items", "string[]");
        assert!(written);
        assert_eq!(
            actual,
            source("/**\n     * @param string[] $items the items\n     */\n    ")
        );
    }

    #[test]
    fn set_tag_type_skips_several_return_tags() {
        let before = "/**\n     * @return array\n     * @return mixed\n     */\n    ";
        let (written, _) = set_on_method(before, "@return", "", "int[]");
        assert!(!written);
    }
}
