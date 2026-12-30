//! Docblock handling shared by the rules that read or prune annotation lines:
//! finding the doc comment of a declaration, parsing its tags, printing a
//! declared type and writing a rewritten docblock back.

use std::collections::HashSet;

use php_parser::ast::{Arena, Node, StmtClass, StmtClassMethod, StmtFunction, StmtPropertyList, Vec};
use php_parser::token::{Token, TokenId};
use php_parser::visitor::printer::{Printer, PrinterState};

use super::nodeutil::text;
use super::tokens;

type Nodes<'a> = Option<Vec<'a, Node<'a>>>;

fn first_attribute<'a>(groups: &Nodes<'a>) -> Option<&'a Token<'a>> {
    match groups.as_deref()?.first()? {
        Node::AttributeGroup(group) => group.open_attribute_tkn,
        _ => None,
    }
}

fn first_attribute_mut<'t, 'a>(groups: &'t mut Nodes<'a>) -> Option<&'t mut &'a Token<'a>> {
    match groups.as_deref_mut()?.first_mut()? {
        Node::AttributeGroup(group) => group.open_attribute_tkn.as_mut(),
        _ => None,
    }
}

fn first_modifier<'a>(modifiers: &Nodes<'a>) -> Option<&'a Token<'a>> {
    match modifiers.as_deref()?.first()? {
        Node::Identifier(identifier) => identifier.identifier_tkn,
        _ => None,
    }
}

fn first_modifier_mut<'t, 'a>(modifiers: &'t mut Nodes<'a>) -> Option<&'t mut &'a Token<'a>> {
    match modifiers.as_deref_mut()?.first_mut()? {
        Node::Identifier(identifier) => identifier.identifier_tkn.as_mut(),
        _ => None,
    }
}

fn has_attributes(groups: &Nodes<'_>) -> bool {
    groups.as_ref().is_some_and(|groups| !groups.is_empty())
}

/// The token carrying a method's docblock: the first attribute, else the first
/// modifier, else the `function` keyword.
pub fn method_leading_token<'a>(node: &StmtClassMethod<'a>) -> Option<&'a Token<'a>> {
    first_attribute(&node.attr_groups)
        .or_else(|| first_modifier(&node.modifiers))
        .or(node.function_tkn)
}

/// Like [`method_leading_token`], as a slot to replace the token in.
pub fn method_leading_token_mut<'t, 'a>(node: &'t mut StmtClassMethod<'a>) -> Option<&'t mut &'a Token<'a>> {
    if let Some(token) = first_attribute_mut(&mut node.attr_groups) {
        return Some(token);
    }
    if let Some(token) = first_modifier_mut(&mut node.modifiers) {
        return Some(token);
    }
    node.function_tkn.as_mut()
}

/// The token carrying a class's docblock: the first attribute, else the first
/// modifier, else the `class` keyword.
pub fn class_leading_token<'a>(node: &StmtClass<'a>) -> Option<&'a Token<'a>> {
    first_attribute(&node.attr_groups)
        .or_else(|| first_modifier(&node.modifiers))
        .or(node.class_tkn)
}

/// Like [`class_leading_token`], as a slot to replace the token in.
pub fn class_leading_token_mut<'t, 'a>(node: &'t mut StmtClass<'a>) -> Option<&'t mut &'a Token<'a>> {
    if let Some(token) = first_attribute_mut(&mut node.attr_groups) {
        return Some(token);
    }
    if let Some(token) = first_modifier_mut(&mut node.modifiers) {
        return Some(token);
    }
    node.class_tkn.as_mut()
}

/// The token carrying a function's docblock: the first attribute, else the
/// `function` keyword.
pub fn function_leading_token<'a>(node: &StmtFunction<'a>) -> Option<&'a Token<'a>> {
    first_attribute(&node.attr_groups).or(node.function_tkn)
}

/// Like [`function_leading_token`], as a slot to replace the token in.
pub fn function_leading_token_mut<'t, 'a>(node: &'t mut StmtFunction<'a>) -> Option<&'t mut &'a Token<'a>> {
    if let Some(token) = first_attribute_mut(&mut node.attr_groups) {
        return Some(token);
    }
    node.function_tkn.as_mut()
}

/// The token carrying a property's docblock: its first modifier. None for an
/// attributed property, whose docblock sits out of reach.
pub fn property_leading_token<'a>(node: &StmtPropertyList<'a>) -> Option<&'a Token<'a>> {
    if has_attributes(&node.attr_groups) {
        return None;
    }
    first_modifier(&node.modifiers)
}

/// Like [`property_leading_token`], as a slot to replace the token in.
pub fn property_leading_token_mut<'t, 'a>(node: &'t mut StmtPropertyList<'a>) -> Option<&'t mut &'a Token<'a>> {
    if has_attributes(&node.attr_groups) {
        return None;
    }
    first_modifier_mut(&mut node.modifiers)
}

/// Index of the last doc comment in the trivia, the one closest to the token.
pub fn comment_index(free_floating: &[Token<'_>]) -> Option<usize> {
    free_floating.iter().rposition(|each| each.id == TokenId::T_DOC_COMMENT)
}

/// Whether a docblock holds nothing beyond `/**`, `*/` and bare `*` lines.
pub fn is_empty(docblock: &str) -> bool {
    docblock.split('\n').all(|line| {
        let trimmed = line.trim();
        let trimmed = trimmed.strip_prefix("/**").unwrap_or(trimmed);
        let trimmed = trimmed.strip_suffix("*/").unwrap_or(trimmed);
        trimmed.trim_start_matches('*').trim().is_empty()
    })
}

/// Collapses doubled blank lines a pruned docblock leaves behind, and drops a
/// blank line touching the `/**` opener or the `*/` closer.
pub fn tidy(docblock: &str) -> String {
    let mut tidied: std::vec::Vec<&str> = std::vec::Vec::new();
    for line in docblock.split('\n') {
        if is_blank_line(line) && tidied.last().is_some_and(|last| is_blank_line(last)) {
            continue;
        }
        tidied.push(line);
    }

    if tidied.len() > 2 && tidied[0].trim().starts_with("/**") && is_blank_line(tidied[1]) {
        tidied.remove(1);
    }

    let last = tidied.len().saturating_sub(1);
    if last > 1 && tidied[last].trim().ends_with("*/") && is_blank_line(tidied[last - 1]) {
        tidied.remove(last - 1);
    }

    tidied.join("\n")
}

fn is_blank_line(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.is_empty() || trimmed == "*"
}

/// The trivia without the doc comment at doc_index and one adjoining
/// whitespace token. What followed the comment keeps its own indentation.
pub fn remove_comment<'a>(free_floating: &[Token<'a>], doc_index: usize) -> std::vec::Vec<Token<'a>> {
    let Some([line_break, indent]) = reindented(free_floating, doc_index) else {
        return remove_with_whitespace(free_floating, doc_index);
    };
    let mut pruned = free_floating.to_vec();
    pruned.splice(doc_index - 1..=doc_index + 1, [line_break, indent]);
    pruned
}

/// The trivia without the doc comment at doc_index and one adjoining
/// whitespace token: the one after it first, else the one before it.
fn remove_with_whitespace<'a>(free_floating: &[Token<'a>], doc_index: usize) -> std::vec::Vec<Token<'a>> {
    let (mut remove_from, mut remove_to) = (doc_index, doc_index + 1);
    if free_floating
        .get(remove_to)
        .is_some_and(|each| each.id == TokenId::T_WHITESPACE)
    {
        remove_to += 1;
    } else if doc_index > 0 && free_floating[doc_index - 1].id == TokenId::T_WHITESPACE {
        remove_from = doc_index - 1;
    }

    let mut pruned = free_floating.to_vec();
    if remove_to <= pruned.len() {
        pruned.drain(remove_from..remove_to);
    }
    pruned
}

/// The line breaks before the comment and the indentation after it, when the
/// comment stood on its own lines at another indentation than what follows.
fn reindented<'a>(free_floating: &[Token<'a>], doc_index: usize) -> Option<[Token<'a>; 2]> {
    let mut line_break = *free_floating.get(doc_index.checked_sub(1)?)?;
    let mut indent = *free_floating.get(doc_index + 1)?;
    if line_break.id != TokenId::T_WHITESPACE || indent.id != TokenId::T_WHITESPACE {
        return None;
    }
    let (before, after) = (line_break.value?, indent.value?);
    let (breaks, old_indent) = before.split_at(before.iter().rposition(|&byte| byte == b'\n')? + 1);
    let new_indent = &after[after.iter().rposition(|&byte| byte == b'\n')? + 1..];
    if old_indent == new_indent {
        return None;
    }
    line_break.value = Some(breaks);
    indent.value = Some(new_indent);
    Some([line_break, indent])
}

/// Prints a type node back to its source text.
pub fn type_to_string(type_node: &Node<'_>) -> String {
    let mut printer = Printer::new(std::vec::Vec::new()).with_state(PrinterState::Php);
    if printer.print(type_node).is_err() {
        return String::new();
    }
    String::from_utf8_lossy(&printer.into_inner()).into_owned()
}

/// Reduces a type to a spelling that ignores whitespace, union member order,
/// `?Foo` against `Foo|null` and the namespace of each member.
pub fn canonical_type(type_text: &str) -> String {
    let mut stripped: String = type_text.split_whitespace().collect();
    if let Some(bare) = stripped.strip_prefix('?') {
        stripped = format!("{bare}|null");
    }

    let mut members: std::vec::Vec<&str> = stripped
        .split('|')
        .map(|member| member.rsplit_once('\\').map_or(member, |(_, short)| short))
        .collect();
    members.sort_unstable();
    members.join("|")
}

/// The typed tags read out of a docblock: `@var` type, `@param` entries in
/// source order and the `@return` tag.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct ParsedDocblock {
    /// Empty when the docblock carries no `@var`.
    pub var_type: String,
    pub params: std::vec::Vec<ParamTag>,
    pub return_tag: Option<ReturnTag>,
}

/// One `@param` entry; the type is empty for a typeless `@param $name`.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct ParamTag {
    pub r#type: String,
    pub name: String,
    pub description: String,
}

/// A `@return` entry.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct ReturnTag {
    pub r#type: String,
    pub description: String,
}

enum Continuation {
    None,
    Param(usize),
    Return,
}

/// Reads the typed tags out of a docblock. Lines below a tag, up to a blank
/// line or the next tag, fold into its description.
pub fn parse(comment: &str) -> ParsedDocblock {
    let mut parsed = ParsedDocblock::default();
    let mut continuation = Continuation::None;

    for line in comment.split('\n') {
        if let Some(param) = parse_param_line(line) {
            parsed.params.push(param);
            continuation = Continuation::Param(parsed.params.len() - 1);
            continue;
        }
        if let Some(return_tag) = parse_return_line(line) {
            continuation = Continuation::None;
            if parsed.return_tag.is_none() {
                parsed.return_tag = Some(return_tag);
                continuation = Continuation::Return;
            }
            continue;
        }
        if let Some(var_type) = parse_var_line(line) {
            if parsed.var_type.is_empty() {
                parsed.var_type = var_type;
            }
            continuation = Continuation::None;
            continue;
        }

        let text = strip_line_scaffolding(line);
        if text.is_empty() || text.starts_with('@') {
            continuation = Continuation::None;
            continue;
        }
        let description = match continuation {
            Continuation::Param(index) => parsed.params.get_mut(index).map(|param| &mut param.description),
            Continuation::Return => parsed.return_tag.as_mut().map(|tag| &mut tag.description),
            Continuation::None => None,
        };
        if let Some(description) = description {
            *description = format!("{description} {text}").trim().to_string();
        }
    }

    parsed
}

/// Reads a single `@param` line naming a variable.
pub fn parse_param_line(line: &str) -> Option<ParamTag> {
    let fields = tag_fields(line, "@param")?;
    let index = fields.iter().position(|field| field.starts_with('$'))?;
    Some(ParamTag {
        r#type: if index > 0 {
            fields[index - 1].to_string()
        } else {
            String::new()
        },
        name: fields[index].to_string(),
        description: fields[index + 1..].join(" "),
    })
}

/// Reads a single `@return` line carrying a type.
pub fn parse_return_line(line: &str) -> Option<ReturnTag> {
    let fields = tag_fields(line, "@return")?;
    let (first, rest) = fields.split_first()?;
    Some(ReturnTag {
        r#type: first.to_string(),
        description: rest.join(" "),
    })
}

fn parse_var_line(line: &str) -> Option<String> {
    tag_fields(line, "@var")?.first().map(|field| field.to_string())
}

/// The words after the tag, when the line opens with it.
fn tag_fields<'l>(line: &'l str, tag: &str) -> Option<std::vec::Vec<&'l str>> {
    let mut fields = strip_line_scaffolding(line).split_whitespace();
    if fields.next()? != tag {
        return None;
    }
    Some(fields.collect())
}

/// One docblock line reduced to its text, without `/**`, `/*`, `*/` and the
/// leading `*`.
fn strip_line_scaffolding(line: &str) -> &str {
    let trimmed = line.trim();
    let trimmed = trimmed.strip_prefix("/**").unwrap_or(trimmed);
    let trimmed = trimmed.strip_prefix("/*").unwrap_or(trimmed);
    let trimmed = trimmed.strip_suffix("*/").unwrap_or(trimmed);
    let trimmed = trimmed.strip_prefix('*').unwrap_or(trimmed);
    trimmed.trim()
}

/// One docblock line opening a tag. Type and variable are read only for
/// `@param`, `@var` and `@return`; any other tag keeps its value in the
/// description.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct TagLine {
    pub name: String,
    pub r#type: String,
    pub variable: String,
    pub description: String,
}

impl TagLine {
    /// The variable without by-reference and variadic markers.
    pub fn variable_name(&self) -> &str {
        self.variable.trim_start_matches(['&', '.'])
    }
}

/// Reads a single docblock line that opens a tag. A type spanning spaces inside
/// brackets (`array<string, int>`) stays one type.
pub fn parse_tag_line(line: &str) -> Option<TagLine> {
    let text = strip_line_scaffolding(line);
    if !text.starts_with('@') {
        return None;
    }

    let (name, mut rest) = match text.find([' ', '\t']) {
        Some(index) => (&text[..index], text[index..].trim()),
        None => (text, ""),
    };
    let mut tag = TagLine {
        name: name.to_string(),
        ..TagLine::default()
    };
    if !matches!(name, "@param" | "@var" | "@return") {
        tag.description = rest.to_string();
        return Some(tag);
    }

    if !is_variable(rest) {
        let (type_text, after) = split_type(rest);
        tag.r#type = type_text.to_string();
        rest = after;
    }
    if name != "@return" && is_variable(rest) {
        let (variable, after) = match rest.find([' ', '\t']) {
            Some(index) => (&rest[..index], &rest[index..]),
            None => (rest, ""),
        };
        tag.variable = variable.to_string();
        rest = after;
    }
    tag.description = rest.trim().to_string();
    Some(tag)
}

fn is_variable(text: &str) -> bool {
    text.trim_start_matches(['&', '.']).starts_with('$')
}

/// Cuts the leading type off a tag value: everything up to the first space
/// outside brackets.
fn split_type(text: &str) -> (&str, &str) {
    let mut depth = 0;
    for (index, character) in text.char_indices() {
        match character {
            '<' | '{' | '(' | '[' => depth += 1,
            '>' | '}' | ')' | ']' => depth -= 1,
            ' ' | '\t' if depth <= 0 => return (&text[..index], text[index..].trim()),
            _ => {}
        }
    }
    (text, "")
}

/// Drops every tag line drop picks, returning the docblock and whether a line
/// went. A tag continuing onto the next line stays, and so does a tag sharing
/// its line with the `/**` or `*/` of a multi-line docblock. A blank line left
/// doubled, or touching the opener or closer, goes too.
pub fn remove_tag_lines(comment: &str, mut drop: impl FnMut(&TagLine) -> bool) -> (String, bool) {
    let mut lines: std::vec::Vec<&str> = comment.split('\n').collect();
    let mut changed = false;

    let mut index = 0;
    while index < lines.len() {
        if !is_removable_tag_line(&lines, index, &mut drop) {
            index += 1;
            continue;
        }

        changed = true;
        lines.remove(index);

        let next = index;
        if index == 0 {
            continue;
        }
        let previous = index - 1;
        if is_blank_line(lines[previous])
            && (next >= lines.len() || is_blank_line(lines[next]) || is_closer_line(lines[next]))
        {
            lines.remove(previous);
            index -= 1;
        } else if lines[previous].trim() == "/**" && next < lines.len() && is_blank_line(lines[next]) {
            lines.remove(next);
        }
    }

    (lines.join("\n"), changed)
}

fn is_removable_tag_line(lines: &[&str], index: usize, drop: &mut impl FnMut(&TagLine) -> bool) -> bool {
    let line = lines[index];
    let Some(tag) = parse_tag_line(line) else {
        return false;
    };
    if !drop(&tag) {
        return false;
    }

    if lines.len() > 1 && (line.contains("/**") || line.contains("*/")) {
        return false;
    }

    if let Some(next) = lines.get(index + 1) {
        let next = strip_line_scaffolding(next);
        if !next.is_empty() && !next.starts_with('@') {
            return false;
        }
    }
    true
}

fn is_closer_line(line: &str) -> bool {
    line.trim() == "*/"
}

/// Removes the given lines of a multi-line docblock the way Rector's
/// format-preserving printer does: each removed tag goes with its line, and
/// blank lines left trailing go too, unless the docblock ended with one.
/// Unlike Rector, a blank line left doubled or right below the `/**` goes as
/// well, and text past a blank line stays while the removed tag goes. Where a
/// kept tag above would take the text over, the text of a `@return` moves above
/// the first tag, and any other tag stays. A blank line parts the text from a
/// tag right below. Returns an empty string when only
/// blank nodes stay, and None for a docblock not opened by a bare `/**` line
/// and closed by a bare `*/` line. A removed tag continued on the next line
/// stays.
pub fn rector_remove_lines(comment: &str, removed: &std::collections::HashSet<usize>) -> Option<String> {
    let lines: std::vec::Vec<&str> = comment.split('\n').collect();
    let closer = lines.len().checked_sub(1)?;
    if closer < 1 || lines[0].trim() != "/**" || lines[closer].trim() != "*/" {
        return None;
    }

    // the nodes phpdoc-parser reads: a text or tag line with the lines that
    // continue it, or a blank line of its own
    let mut nodes: std::vec::Vec<(usize, usize)> = std::vec::Vec::new();
    let mut moved_text: Option<(usize, usize)> = None;
    // the blank line below a removed `@return`, to part the text under it from the next tag
    let mut text_blank: Option<&str> = None;
    let mut index = 1;
    while index < closer {
        let start = index;
        index += 1;
        let followed_by_blank = removed.contains(&start) && is_rector_blank(lines[index]);
        let moves_text = followed_by_blank && is_return_tag(lines[start]) && follows_kept_tag(&lines, &nodes, removed);
        if moves_text {
            nodes.push((start, start));
            let mut text = index;
            while text < closer && is_rector_blank(lines[text]) {
                text += 1;
            }
            if text < closer && !rector_content(lines[text]).starts_with('@') {
                let mut end = text;
                index = text + 1;
                while index < closer && !rector_content(lines[index]).starts_with('@') {
                    if !is_rector_blank(lines[index]) {
                        end = index;
                    }
                    index += 1;
                }
                moved_text = Some((text, end));
                index = end + 1;
            }
            continue;
        }
        let text_is_apart = followed_by_blank && !follows_kept_tag(&lines, &nodes, removed);
        if text_is_apart && is_return_tag(lines[start]) {
            text_blank = Some(lines[index]);
        }
        if !is_rector_blank(lines[start]) && !text_is_apart {
            loop {
                let mut next = index;
                while next < closer && is_rector_blank(lines[next]) {
                    next += 1;
                }
                if next >= closer || rector_content(lines[next]).starts_with('@') {
                    break;
                }
                index = next + 1;
            }
        }
        nodes.push((start, index - 1));
    }

    // a tag continued on the next lines has a description, Rector keeps it; a blank line goes only with a tag
    let is_removed =
        |&(start, end): &(usize, usize)| removed.contains(&start) && end == start && !is_rector_blank(lines[start]);
    if nodes
        .iter()
        .all(|node| is_removed(node) || is_rector_blank(lines[node.0]))
    {
        return Some(String::new());
    }

    let mut kept: std::vec::Vec<(usize, usize)> = std::vec::Vec::new();
    let mut removed_since_kept = false;
    for node in &nodes {
        if is_removed(node) {
            removed_since_kept = true;
            continue;
        }
        let blank = is_rector_blank(lines[node.0]);
        let follows_blank_or_opener = kept.last().is_none_or(|&(start, _)| is_rector_blank(lines[start]));
        if !(blank && removed_since_kept && follows_blank_or_opener) {
            kept.push(*node);
        }
        removed_since_kept = false;
    }

    let ends_blank = nodes.last().is_some_and(|&(start, _)| is_rector_blank(lines[start]));
    if !ends_blank {
        while kept.last().is_some_and(|&(start, _)| is_rector_blank(lines[start])) {
            kept.pop();
        }
    }

    let mut output: std::vec::Vec<&str> = vec![lines[0]];
    for &(start, end) in &kept {
        if rector_content(lines[start]).starts_with('@')
            && let Some((text_start, text_end)) = moved_text.take()
        {
            // the line above the text is the blank one that parted it from the tag
            let blank = lines[text_start - 1];
            if output.len() > 1 && !output.last().is_some_and(|line| is_rector_blank(line)) {
                output.push(blank);
            }
            output.extend_from_slice(&lines[text_start..=text_end]);
            output.push(blank);
        }
        if rector_content(lines[start]).starts_with('@')
            && let Some(blank) = text_blank.take()
            && output.len() > 1
            && !output.last().is_some_and(|line| is_rector_blank(line))
        {
            output.push(blank);
        }
        output.extend_from_slice(&lines[start..=end]);
    }
    output.push(lines[closer]);
    Some(output.join("\n").replace(" \n", "\n"))
}

/// Whether the closest text or tag that stays is a tag, which would take over
/// the text below a removed tag as its own description.
fn follows_kept_tag(lines: &[&str], nodes: &[(usize, usize)], removed: &std::collections::HashSet<usize>) -> bool {
    nodes
        .iter()
        .rev()
        .find(|&&(start, end)| !is_rector_blank(lines[start]) && !(removed.contains(&start) && start == end))
        .is_some_and(|&(start, _)| rector_content(lines[start]).starts_with('@'))
}

fn is_return_tag(line: &str) -> bool {
    rector_content(line).split_whitespace().next() == Some("@return")
}

/// A docblock line holding nothing past its leading `*` and one space, as
/// phpdoc-parser's end-of-line token reads it.
fn is_rector_blank(line: &str) -> bool {
    rector_content(line).is_empty()
}

fn rector_content(line: &str) -> &str {
    let rest = line.trim_start_matches([' ', '\t']);
    let rest = match rest.strip_prefix('*') {
        Some(after) if !after.starts_with('/') => after,
        _ => rest,
    };
    rest.strip_prefix(' ').unwrap_or(rest)
}

/// Writes a rewritten docblock back onto its carrier, removing the comment
/// with one adjoining blank when nothing but scaffolding is left.
pub fn update<'a>(arena: &'a Arena, carrier: &mut &'a Token<'a>, doc_index: usize, new_value: &str) {
    let free_floating = carrier.free_floating.unwrap_or_default();
    if doc_index >= free_floating.len() {
        return;
    }
    let trivia = if is_empty(new_value) {
        // an attribute may take the place of the comment, at its indentation
        remove_with_whitespace(free_floating, doc_index)
    } else {
        let mut trivia = free_floating.to_vec();
        let value: &'a str = arena.alloc_str(new_value);
        trivia[doc_index].value = Some(value.as_bytes());
        trivia
    };
    *carrier = tokens::with_trivia(arena, carrier, alloc_trivia(arena, trivia));
}

fn alloc_trivia<'a>(arena: &'a Arena, trivia: std::vec::Vec<Token<'a>>) -> tokens::Trivia<'a> {
    if trivia.is_empty() {
        return None;
    }
    Some(arena.alloc_slice_copy(&trivia))
}

/// Index and text of the doc comment directly preceding the carrier.
pub fn doc_comment<'a>(carrier: Option<&Token<'a>>) -> Option<(usize, &'a str)> {
    let free_floating = carrier?.free_floating?;
    let doc_index = comment_index(free_floating)?;
    Some((doc_index, text(free_floating[doc_index].value)))
}

/// Drops the tag lines drop picks from the doc comment on the carrier,
/// reporting whether anything changed.
pub fn remove_tags<'a>(
    arena: &'a Arena,
    carrier: Option<&mut &'a Token<'a>>,
    drop: impl FnMut(&TagLine) -> bool,
) -> bool {
    let Some(carrier) = carrier else {
        return false;
    };
    let Some((doc_index, comment)) = doc_comment(Some(carrier)) else {
        return false;
    };
    let (new_value, changed) = remove_tag_lines(comment, drop);
    if changed {
        update(arena, carrier, doc_index, &new_value);
    }
    changed
}

/// Counts the lines of a docblock opening the named tag.
pub fn count_tags(comment: &str, name: &str) -> usize {
    comment
        .split('\n')
        .filter(|line| parse_tag_line(line).is_some_and(|tag| tag.name == name))
        .count()
}

/// Appends the tags to the docblock on the carrier, or writes a new one ahead
/// of it, reporting whether it did. A single-line docblock, or a carrier led by
/// a plain comment, is left alone.
pub fn add_tags<'a>(arena: &'a Arena, carrier: Option<&mut &'a Token<'a>>, tags: &[impl AsRef<str>]) -> bool {
    let Some(carrier) = carrier else {
        return false;
    };
    if tags.is_empty() {
        return false;
    }
    let free_floating = carrier.free_floating.unwrap_or_default();
    let mut doc_index = None;
    for (index, each) in free_floating.iter().enumerate() {
        match each.id {
            TokenId::T_DOC_COMMENT => doc_index = Some(index),
            TokenId::T_WHITESPACE => {}
            _ => return false,
        }
    }

    let Some(doc_index) = doc_index else {
        let Some(whitespace) = free_floating.last() else {
            return false;
        };
        let whitespace = text(whitespace.value);
        let indent = whitespace.rsplit_once('\n').map_or(whitespace, |(_, indent)| indent);
        let mut comment = String::from("/**");
        for tag in tags {
            comment.push_str(&format!("\n{indent} * {}", tag.as_ref()));
        }
        comment.push_str(&format!("\n{indent} */"));

        let mut trivia = free_floating.to_vec();
        trivia.push(*tokens::token(arena, TokenId::T_DOC_COMMENT, &comment));
        trivia.push(*tokens::token(arena, TokenId::T_WHITESPACE, &format!("\n{indent}")));
        *carrier = tokens::with_trivia(arena, carrier, alloc_trivia(arena, trivia));
        return true;
    };

    let comment = text(free_floating[doc_index].value);
    let mut lines: std::vec::Vec<String> = comment.split('\n').map(str::to_string).collect();
    let Some(closer) = lines.pop() else {
        return false;
    };
    if lines.is_empty() || closer.trim() != "*/" {
        return false;
    }
    let indent = closer.find("*/").map_or("", |index| &closer[..index]);
    for tag in tags {
        lines.push(format!("{indent}* {}", tag.as_ref()));
    }
    lines.push(closer.clone());

    let mut trivia = free_floating.to_vec();
    trivia[doc_index] = *tokens::with_value(arena, &trivia[doc_index], &lines.join("\n"));
    *carrier = tokens::with_trivia(arena, carrier, alloc_trivia(arena, trivia));
    true
}

/// The token carrying a method's docblock: the first modifier, else the
/// `function` keyword. None for an attributed method, whose docblock sits out
/// of reach, or a first modifier that is no identifier.
pub fn leading_token_mut<'t, 'a>(node: &'t mut StmtClassMethod<'a>) -> Option<&'t mut &'a Token<'a>> {
    if has_attributes(&node.attr_groups) {
        return None;
    }
    if node.modifiers.as_ref().is_some_and(|modifiers| !modifiers.is_empty()) {
        return first_modifier_mut(&mut node.modifiers);
    }
    node.function_tkn.as_mut()
}

/// Reads a `@param <type>` line naming no variable and carrying nothing but
/// the type.
pub fn parse_nameless_param_line(line: &str) -> Option<String> {
    let fields = tag_fields(line, "@param")?;
    match fields.as_slice() {
        [only] if !only.starts_with('$') => Some(only.to_string()),
        _ => None,
    }
}

/// Like [`leading_token_mut`], read only.
pub fn leading_token<'a>(node: &StmtClassMethod<'a>) -> Option<&'a Token<'a>> {
    if has_attributes(&node.attr_groups) {
        return None;
    }
    if node.modifiers.as_ref().is_some_and(|modifiers| !modifiers.is_empty()) {
        return first_modifier(&node.modifiers);
    }
    node.function_tkn
}

/// The token carrying an interface's docblock: the first attribute, else the
/// `interface` keyword.
pub fn interface_leading_token<'a>(node: &php_parser::ast::StmtInterface<'a>) -> Option<&'a Token<'a>> {
    first_attribute(&node.attr_groups).or(node.interface_tkn)
}

/// The token carrying a trait's docblock: the first attribute, else the
/// `trait` keyword.
pub fn trait_leading_token<'a>(node: &php_parser::ast::StmtTrait<'a>) -> Option<&'a Token<'a>> {
    first_attribute(&node.attr_groups).or(node.trait_tkn)
}

/// The lowercased members of a type, whitespace dropped, `?T` read as `T|null`, sorted and deduplicated.
pub fn type_members(type_text: &str) -> std::vec::Vec<String> {
    let mut stripped: String = type_text.split_whitespace().collect();
    if let Some(bare) = stripped.strip_prefix('?') {
        stripped = format!("{bare}|null");
    }
    let mut members: std::vec::Vec<String> = stripped.to_lowercase().split('|').map(str::to_string).collect();
    members.sort();
    members.dedup();
    members
}

/// [`type_members`] of a docblock type, with the scalar aliases PHPStan reads there under their native names, e.g.
/// `boolean` as `bool`.
pub fn doc_type_members(type_text: &str) -> std::vec::Vec<String> {
    let mut members: std::vec::Vec<String> = type_members(type_text)
        .into_iter()
        .map(|member| match member.as_str() {
            "boolean" => "bool".to_string(),
            "integer" => "int".to_string(),
            "double" => "float".to_string(),
            _ => member,
        })
        .collect();
    members.sort();
    members.dedup();
    members
}

/// The token carrying a promoted parameter's docblock: its first modifier. None for an attributed
/// parameter, whose docblock sits out of reach.
pub fn parameter_leading_token<'a>(node: &php_parser::ast::Parameter<'a>) -> Option<&'a Token<'a>> {
    if has_attributes(&node.attr_groups) {
        return None;
    }
    first_modifier(&node.modifiers)
}

/// Like [`parameter_leading_token`], as a slot to replace the token in.
pub fn parameter_leading_token_mut<'t, 'a>(
    node: &'t mut php_parser::ast::Parameter<'a>,
) -> Option<&'t mut &'a Token<'a>> {
    if has_attributes(&node.attr_groups) {
        return None;
    }
    first_modifier_mut(&mut node.modifiers)
}

/// Like [`interface_leading_token`], as a slot to replace the token in.
pub fn interface_leading_token_mut<'t, 'a>(
    node: &'t mut php_parser::ast::StmtInterface<'a>,
) -> Option<&'t mut &'a Token<'a>> {
    if let Some(token) = first_attribute_mut(&mut node.attr_groups) {
        return Some(token);
    }
    node.interface_tkn.as_mut()
}

/// Like [`trait_leading_token`], as a slot to replace the token in.
pub fn trait_leading_token_mut<'t, 'a>(node: &'t mut php_parser::ast::StmtTrait<'a>) -> Option<&'t mut &'a Token<'a>> {
    if let Some(token) = first_attribute_mut(&mut node.attr_groups) {
        return Some(token);
    }
    node.trait_tkn.as_mut()
}

/// The lowercased names docblocks declare with a `@template` tag, or declare or import as a type alias,
/// in any variant.
pub fn declared_names(comments: &str) -> HashSet<String> {
    let mut names = HashSet::new();
    for tag in comments.split('@').skip(1) {
        let mut fields = tag.split_whitespace();
        let Some(tag_name) = fields.next() else {
            continue;
        };
        let is_alias = matches!(
            tag_name,
            "phpstan-type" | "psalm-type" | "phan-type" | "phpstan-import-type" | "psalm-import-type"
        );
        if !is_alias && !tag_name.contains("template") {
            continue;
        }
        names.extend(fields.next().and_then(leading_name));
        // `@psalm-import-type Name from Other as Alias`
        if tag_name.ends_with("import-type") && fields.next() == Some("from") && fields.nth(1) == Some("as") {
            names.extend(fields.next().and_then(leading_name));
        }
    }
    names
}

/// The lowercased identifier the text starts with, `Name` of `Name=int`.
fn leading_name(text: &str) -> Option<String> {
    let end = text
        .find(|character: char| !(character.is_ascii_alphanumeric() || character == '_'))
        .unwrap_or(text.len());
    let starts_well = text.starts_with(|character: char| character.is_ascii_alphabetic() || character == '_');
    starts_well.then(|| text[..end].to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trivia_token<'a>(arena: &'a Arena, id: TokenId, value: &str) -> Token<'a> {
        *tokens::token(arena, id, value)
    }

    #[test]
    fn add_tags_cases() {
        type Case<'c> = (&'c str, &'c [(TokenId, &'c str)], &'c str, bool);
        let cases: [Case; 4] = [
            (
                "creates a docblock",
                &[(TokenId::T_WHITESPACE, "\n\n    ")],
                "\n\n    /**\n     * @see Foo\n     */\n    ",
                true,
            ),
            (
                "appends to a docblock",
                &[
                    (TokenId::T_WHITESPACE, "\n    "),
                    (TokenId::T_DOC_COMMENT, "/**\n     * Some text\n     */"),
                    (TokenId::T_WHITESPACE, "\n    "),
                ],
                "\n    /**\n     * Some text\n     * @see Foo\n     */\n    ",
                true,
            ),
            (
                "skips a single-line docblock",
                &[(TokenId::T_DOC_COMMENT, "/** text */"), (TokenId::T_WHITESPACE, "\n")],
                "/** text */\n",
                false,
            ),
            (
                "skips a plain comment",
                &[(TokenId::T_COMMENT, "// text"), (TokenId::T_WHITESPACE, "\n")],
                "// text\n",
                false,
            ),
        ];

        for (name, free_floating, expected, added) in cases {
            let arena = Arena::new();
            let trivia: std::vec::Vec<Token> = free_floating
                .iter()
                .map(|(id, value)| trivia_token(&arena, *id, value))
                .collect();
            let mut carrier: &Token = tokens::with_trivia(
                &arena,
                tokens::token(&arena, TokenId::T_STRING, "foo"),
                Some(arena.alloc_slice_copy(&trivia)),
            );
            assert_eq!(add_tags(&arena, Some(&mut carrier), &["@see Foo"]), added, "{name}");
            let actual: String = carrier
                .free_floating
                .unwrap_or_default()
                .iter()
                .map(|each| text(each.value))
                .collect();
            assert_eq!(actual, expected, "{name}");
        }
    }

    #[test]
    fn parse_reads_tags() {
        let parsed =
            parse("/**\n * @var Invoice\n * @param string $name the label\n * @param $count\n * @return self\n */");

        assert_eq!(parsed.var_type, "Invoice");
        assert_eq!(parsed.params.len(), 2);
        assert_eq!(parsed.params[0].r#type, "string");
        assert_eq!(parsed.params[0].name, "$name");
        assert_eq!(parsed.params[0].description, "the label");
        assert_eq!(parsed.params[1].r#type, "");
        assert_eq!(parsed.params[1].name, "$count");
        assert_eq!(parsed.params[1].description, "");
        let return_tag = parsed.return_tag.expect("a return tag");
        assert_eq!(return_tag.r#type, "self");
        assert_eq!(return_tag.description, "");
    }

    #[test]
    fn parse_array_shape_folds_into_return_description() {
        let comment = "/**\n * @return array\n *     [\n *         9991 => [\n *             amount: \"500.00\",\n \
            *         ],\n *     ]\n */";
        let return_tag = parse(comment).return_tag.expect("a return tag");
        assert_eq!(return_tag.r#type, "array");
        assert!(!return_tag.description.is_empty());
    }

    #[test]
    fn parse_blank_line_ends_description_block() {
        let parsed = parse("/**\n * @param int $count\n *\n * loose trailing prose\n */");
        assert_eq!(parsed.params.len(), 1);
        assert_eq!(parsed.params[0].description, "");
    }

    #[test]
    fn parse_no_tags() {
        assert_eq!(parse("/**\n * Builds invoices.\n */"), ParsedDocblock::default());
    }

    #[test]
    fn parse_param_line_cases() {
        let cases = [
            (" * @param Foo $bar", Some(("Foo", "$bar", ""))),
            (" * @param Foo $bar the widget", Some(("Foo", "$bar", "the widget"))),
            (" * @param $bar", Some(("", "$bar", ""))),
            (" * @param Foo|Bar $bar", Some(("Foo|Bar", "$bar", ""))),
            (" * @return Foo", None),
            (" * @param Foo", None),
        ];
        for (line, expected) in cases {
            let actual = parse_param_line(line);
            let actual = actual
                .as_ref()
                .map(|p| (p.r#type.as_str(), p.name.as_str(), p.description.as_str()));
            assert_eq!(actual, expected, "{line}");
        }
    }

    #[test]
    fn parse_return_line_cases() {
        let cases = [
            (" * @return self", Some(("self", ""))),
            (" * @return self the built widget", Some(("self", "the built widget"))),
            (" * @param Foo $bar", None),
        ];
        for (line, expected) in cases {
            let actual = parse_return_line(line);
            let actual = actual.as_ref().map(|r| (r.r#type.as_str(), r.description.as_str()));
            assert_eq!(actual, expected, "{line}");
        }
    }

    fn tag_line(name: &str, type_text: &str, variable: &str, description: &str) -> TagLine {
        TagLine {
            name: name.to_string(),
            r#type: type_text.to_string(),
            variable: variable.to_string(),
            description: description.to_string(),
        }
    }

    #[test]
    fn parse_tag_line_cases() {
        let cases = [
            (
                " * @var array<string, int> $rows the rows",
                tag_line("@var", "array<string, int>", "$rows", "the rows"),
            ),
            ("/** @var string */", tag_line("@var", "string", "", "")),
            (" * @param ...$items", tag_line("@param", "", "...$items", "")),
            (
                " * @return int $notVariable",
                tag_line("@return", "int", "", "$notVariable"),
            ),
            (" * @readonly", tag_line("@readonly", "", "", "")),
        ];
        for (line, expected) in cases {
            assert_eq!(parse_tag_line(line), Some(expected), "{line}");
        }

        assert_eq!(parse_tag_line(" * Some summary"), None);
    }

    #[test]
    fn remove_tag_lines_cases() {
        let cases = [
            (
                "drops a blank line left touching the closer, keeping a doubled blank elsewhere",
                "/**\n * Summary\n *\n *\n * More\n *\n * @var int\n */",
                "/**\n * Summary\n *\n *\n * More\n */",
            ),
            (
                "drops a blank line left touching the opener",
                "/**\n * @var int\n *\n * More\n */",
                "/**\n * More\n */",
            ),
            (
                "keeps a tag continuing onto the next line",
                "/**\n * @var int\n *      explained here\n */",
                "/**\n * @var int\n *      explained here\n */",
            ),
            ("empties a single-line docblock", "/** @var int */", ""),
        ];
        for (name, comment, expected) in cases {
            let (actual, _) = remove_tag_lines(comment, |tag| tag.name == "@var");
            assert_eq!(actual, expected, "{name}");
        }
    }

    #[test]
    fn rector_remove_lines_cases() {
        let cases = [
            (
                "drops a blank line left before the closer",
                "/**\n * Whether it is private.\n *\n * @param string $ip\n */",
                vec![3],
                "/**\n * Whether it is private.\n */",
            ),
            (
                "drops every blank line left before the closer",
                "/**\n * Whether it is private.\n *\n * @param string $ip\n *\n * @return bool\n */",
                vec![3, 5],
                "/**\n * Whether it is private.\n */",
            ),
            (
                "keeps one of the blank lines around a removed tag",
                "/**\n * Whether it is private.\n *\n * @param string $ip\n *\n * @return bool\n */",
                vec![3],
                "/**\n * Whether it is private.\n *\n * @return bool\n */",
            ),
            (
                "keeps one blank line between description and next tag",
                "/**\n * Validates.\n *\n * @return bool\n *\n * @throws Exception\n */",
                vec![3],
                "/**\n * Validates.\n *\n * @throws Exception\n */",
            ),
            (
                "drops a blank line left below the opener",
                "/**\n * @param int $a\n *\n * @return bool\n */",
                vec![1],
                "/**\n * @return bool\n */",
            ),
            (
                "keeps a doubled blank line it did not create",
                "/**\n * Summary\n *\n *\n * More\n *\n * @var int\n */",
                vec![6],
                "/**\n * Summary\n *\n *\n * More\n */",
            ),
        ];
        for (name, comment, removed, expected) in cases {
            let removed = removed.into_iter().collect();
            assert_eq!(
                rector_remove_lines(comment, &removed).as_deref(),
                Some(expected),
                "{name}"
            );
        }
    }

    #[test]
    fn rector_remove_lines_keeps_a_blank_line_doubled_before() {
        let comment = "/**\n * Summary\n *\n *\n * More\n *\n * @param string $ip\n * @return bool\n */";
        let removed = std::collections::HashSet::from([3, 6]);
        assert_eq!(
            rector_remove_lines(comment, &removed).as_deref(),
            Some("/**\n * Summary\n *\n *\n * More\n *\n * @return bool\n */")
        );
    }
}
