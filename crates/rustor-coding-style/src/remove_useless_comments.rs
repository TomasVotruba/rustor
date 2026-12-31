//! Drops comments that add nothing over the code: IDE-generated headers and
//! TODOs, a docblock or summary that only repeats the symbol's name, and a
//! `@var Type $this` in a class method. A docblock that says something real is kept.

use std::collections::HashSet;

use php_parser::ast::{Arena, Node, StmtPropertyList};
use php_parser::token::{Token, TokenId};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::commentwalk::{self, Edit};
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::methodvoid;
use rustor_base::rule::internal::nodeutil;
use rustor_base::rule::internal::nodewalk;
use rustor_base::rule::internal::tokens;

/// Removes useless comments and name-repeating docblocks.
pub struct RemoveUselessComments;

impl Rule for RemoveUselessComments {
    fn name(&self) -> &'static str {
        "remove-useless-comments"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        let dead_var_this = dead_var_this_comments(root);
        commentwalk::edit_with_id(arena, root, &mut |id, comment| {
            let edit = edit_comment(id, comment, dead_var_this.contains(&comment.as_ptr()));
            changed |= !matches!(edit, Edit::Keep);
            edit
        });

        nodewalk::inspect_mut(root, &mut |node| {
            match node {
                Node::StmtClass(class) => {
                    if let Some(name) = nodeutil::identifier_name(class.name.as_ref()) {
                        changed |= remove_name_repeat(arena, docblock::class_leading_token_mut(class), name);
                        changed |= remove_summary(arena, docblock::class_leading_token_mut(class), |comment| {
                            drop_class_summary_lines(comment, name)
                        });
                    }
                }
                Node::StmtInterface(interface) => {
                    if let Some(name) = nodeutil::identifier_name(interface.name.as_ref()) {
                        changed |= remove_name_repeat(arena, docblock::interface_leading_token_mut(interface), name);
                        changed |= remove_summary(arena, docblock::interface_leading_token_mut(interface), |comment| {
                            drop_class_summary_lines(comment, name)
                        });
                    }
                }
                Node::StmtTrait(r#trait) => {
                    if let Some(name) = nodeutil::identifier_name(r#trait.name.as_ref()) {
                        changed |= remove_name_repeat(arena, docblock::trait_leading_token_mut(r#trait), name);
                        changed |= remove_summary(arena, docblock::trait_leading_token_mut(r#trait), |comment| {
                            drop_class_summary_lines(comment, name)
                        });
                    }
                }
                Node::StmtClassMethod(method) => {
                    if let Some(name) = nodeutil::identifier_name(method.name.as_ref()) {
                        changed |= remove_name_repeat(arena, docblock::leading_token_mut(method), name);
                        if equal_fold(name, "__construct") {
                            changed |= remove_summary(arena, docblock::leading_token_mut(method), |comment| {
                                drop_constructor_summary_lines(comment)
                            });
                        } else {
                            let is_public = methodvoid::is_public(method);
                            changed |= remove_summary(arena, docblock::leading_token_mut(method), |comment| {
                                drop_name_summary_lines(comment, name, is_public)
                            });
                        }
                    }
                }
                Node::StmtFunction(function) => {
                    if let Some(name) = nodeutil::identifier_name(function.name.as_ref()) {
                        changed |= remove_name_repeat(arena, docblock::function_leading_token_mut(function), name);
                    }
                }
                Node::StmtPropertyList(property) => {
                    if let Some(name) = first_property_name(property) {
                        changed |= remove_name_repeat(arena, docblock::property_leading_token_mut(property), name);
                        changed |= remove_summary(arena, docblock::property_leading_token_mut(property), |comment| {
                            drop_property_name_summary(comment, name)
                        });
                    }
                }
                _ => {}
            }
            true
        });
        changed
    }
}

/// The `@var Type $this` comments in class methods, where the class already tells the type. A script
/// included from a method, a closure bound to another object and a trait need the comment.
fn dead_var_this_comments(root: &Node<'_>) -> HashSet<*const u8> {
    let mut any = false;
    for_each_var_this(root, &mut |_| any = true);
    let mut dead = HashSet::new();
    if !any {
        return dead;
    }

    // an outer node comes first, so the closest class or closure decides
    nodewalk::inspect(root, &mut |node| {
        match node {
            Node::StmtClass(class) => {
                for method in class.stmts.iter().flatten() {
                    if matches!(method, Node::StmtClassMethod(_)) {
                        for_each_var_this(method, &mut |comment| {
                            dead.insert(comment);
                        });
                    }
                }
            }
            Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtTrait(_) => {
                for_each_var_this(node, &mut |comment| {
                    dead.remove(&comment);
                });
            }
            _ => {}
        }
        true
    });
    dead
}

/// Calls found with the address of every comment saying only `@var Type $this`.
fn for_each_var_this(node: &Node<'_>, found: &mut dyn FnMut(*const u8)) {
    nodewalk::for_each_token(node, &mut |token| {
        for floating in token.free_floating.into_iter().flatten() {
            if floating.id != TokenId::T_COMMENT && floating.id != TokenId::T_DOC_COMMENT {
                continue;
            }
            let value = floating.value.unwrap_or_default();
            if std::str::from_utf8(value).is_ok_and(is_var_this) {
                found(value.as_ptr());
            }
        }
    });
}

/// Removes IDE headers and TODOs, the Doctrine note and dead `@var $this` comments, rewriting a docblock
/// when only some of its lines are headers.
fn edit_comment(id: TokenId, comment: &str, is_dead_var_this: bool) -> Edit {
    if is_dead_var_this {
        return Edit::Remove;
    }
    let mut rewritten = None;
    if id == TokenId::T_DOC_COMMENT {
        let (new_value, changed) = drop_header_lines(comment);
        if changed {
            let new_value = docblock::tidy(&new_value);
            if docblock::is_empty(&new_value) {
                return Edit::Remove;
            }
            rewritten = Some(new_value);
        }
    } else {
        let lines = content_lines(comment);
        if lines.len() == 1 && comment.starts_with("//") && is_ide_todo(&lines[0]) {
            return Edit::RemoveTrailing;
        }
        // the walker drops a `//` comment without pulling the next line up
        if !lines.is_empty() && lines.iter().all(|line| is_ide_header_line(line)) {
            return Edit::Remove;
        }
    }

    rewritten.map_or(Edit::Keep, Edit::Rewrite)
}

/// Whether a comment says nothing but `@var <type> $this`.
fn is_var_this(comment: &str) -> bool {
    let lines = content_lines(comment);
    lines.len() == 1 && is_var_this_line(&lines[0])
}

/// Matches `^@var\s+\S+\s+\$this\b`.
fn is_var_this_line(line: &str) -> bool {
    let Some(rest) = line.strip_prefix("@var") else {
        return false;
    };
    let bytes = rest.as_bytes();
    let type_start = skip(bytes, 0, is_space);
    let type_end = skip(bytes, type_start, |character| !is_space(character));
    let name_start = skip(bytes, type_end, is_space);
    if type_start == 0 || type_end == type_start || name_start == type_end {
        return false;
    }
    rest[name_start..].starts_with("$this")
        && bytes
            .get(name_start + "$this".len())
            .is_none_or(|&character| !is_word(character))
}

/// Removes every IDE-header and Doctrine note line from a docblock. A `User:`/`Date:`/`Time:`
/// line counts only next to a PhpStorm/IntelliJ credit line.
fn drop_header_lines(comment: &str) -> (String, bool) {
    let has_credit = comment
        .split('\n')
        .any(|line| is_ide_credit_line(&strip_scaffolding(line)));
    let has_doctrine_note = comment.contains(DOCTRINE_NOTE[0]);

    drop_lines(comment, |line| {
        let stripped = strip_scaffolding(line);
        is_ide_credit_line(&stripped)
            || (has_credit && is_ide_header_field(&stripped))
            || (has_doctrine_note && DOCTRINE_NOTE.contains(&stripped.as_str()))
    })
}

/// The note Doctrine writes above each repository it generates.
const DOCTRINE_NOTE: [&str; 2] = [
    "This class was generated by the Doctrine ORM. Add your own custom",
    "repository methods below.",
];

/// Whether the text is a TODO PhpStorm leaves in a generated method.
fn is_ide_todo(text: &str) -> bool {
    text == "TODO: Change the autogenerated stub"
        || text
            .strip_prefix("TODO: Implement ")
            .and_then(|rest| rest.strip_suffix("() method."))
            .is_some_and(|name| !name.is_empty() && name.bytes().all(is_word))
}

fn is_ide_header_line(line: &str) -> bool {
    is_ide_credit_line(line) || is_ide_header_field(line)
}

fn is_ide_credit_line(line: &str) -> bool {
    let lower = line.to_lowercase();
    lower.contains("created by phpstorm") || lower.contains("created by intellij idea")
}

/// Matches `(?i)^(user|date|time):\s+\S`. The space tells it from `User::save()` and `user:password`.
fn is_ide_header_field(line: &str) -> bool {
    let bytes = line.as_bytes();
    let field = ["user", "date", "time"]
        .into_iter()
        .any(|field| bytes.len() > field.len() && bytes[..field.len()].eq_ignore_ascii_case(field.as_bytes()));
    if !field || bytes[4] != b':' {
        return false;
    }
    let value_start = skip(bytes, 5, is_space);
    value_start > 5 && value_start < bytes.len()
}

/// Drops the doc comment on the carrier when it only repeats the symbol name,
/// reporting whether it did.
fn remove_name_repeat<'a>(arena: &'a Arena, carrier: Option<&mut &'a Token<'a>>, symbol_name: &str) -> bool {
    let Some(carrier) = carrier else {
        return false;
    };
    let Some((doc_index, comment)) = docblock::doc_comment(Some(carrier)) else {
        return false;
    };
    if !is_name_repeat_docblock(comment, symbol_name) {
        return false;
    }
    let trivia = docblock::remove_comment(carrier.free_floating.unwrap_or_default(), doc_index);
    let trivia = (!trivia.is_empty()).then(|| &*arena.alloc_slice_copy(&trivia));
    *carrier = tokens::with_trivia(arena, carrier, trivia);
    true
}

/// Drops the summary lines drop picks from the doc comment on the carrier,
/// removing the comment when nothing else is left, reporting whether any went.
fn remove_summary<'a>(
    arena: &'a Arena,
    carrier: Option<&mut &'a Token<'a>>,
    drop: impl FnOnce(&str) -> (String, bool),
) -> bool {
    let Some(carrier) = carrier else {
        return false;
    };
    let Some((doc_index, comment)) = docblock::doc_comment(Some(carrier)) else {
        return false;
    };
    let (new_value, changed) = drop(comment);
    if changed {
        docblock::update(arena, carrier, doc_index, &docblock::tidy(&new_value));
    }
    changed
}

/// Removes every `Constructor` / `Foo constructor.` summary line.
fn drop_constructor_summary_lines(comment: &str) -> (String, bool) {
    drop_lines(comment, |line| {
        let text = strip_scaffolding(line);
        is_constructor_summary(text.strip_suffix('.').unwrap_or(&text))
    })
}

/// Matches `(?i)^(\S+\s+)?constructor$`.
fn is_constructor_summary(text: &str) -> bool {
    const WORD: &str = "constructor";
    let bytes = text.as_bytes();
    if bytes.len() < WORD.len() || !bytes[bytes.len() - WORD.len()..].eq_ignore_ascii_case(WORD.as_bytes()) {
        return false;
    }
    let head = &bytes[..bytes.len() - WORD.len()];
    if head.is_empty() {
        return true;
    }
    let word_end = skip(head, 0, |character| !is_space(character));
    word_end > 0 && word_end < head.len() && skip(head, word_end, is_space) == head.len()
}

/// Removes each prose line that only restates the method name; tag lines and
/// the wrapped end of a sentence stay.
fn drop_name_summary_lines(comment: &str, method_name: &str, is_public: bool) -> (String, bool) {
    let mut previous = String::new();
    drop_lines(comment, |line| {
        let text = strip_scaffolding(line);
        let previous = std::mem::replace(&mut previous, text.clone());
        let is_wrapped = !previous.is_empty() && !previous.ends_with(['.', ':', '!', '?']);
        !text.is_empty()
            && !is_wrapped
            && !text.contains('@')
            && (is_name_summary_line(&text, method_name)
                || is_accessor_mixup(&text, method_name)
                || (is_public && is_event_summary(&text, method_name)))
    })
}

/// Removes each `Class Foo` line above the class `Foo`. A line that is part of
/// a longer sentence stays.
fn drop_class_summary_lines(comment: &str, class_name: &str) -> (String, bool) {
    let lines: Vec<String> = comment.split('\n').map(strip_scaffolding).collect();
    let mut index = 0usize;
    drop_lines(comment, |_| {
        let previous = index.checked_sub(1).map_or("", |previous| lines[previous].as_str());
        let next = lines.get(index + 1).map_or("", String::as_str);
        let text = &lines[index];
        index += 1;
        previous.is_empty()
            && (next.is_empty() || next.starts_with(|first: char| first == '@' || first.is_uppercase()))
            && repeats_symbol_name(text, class_name)
    })
}

/// Whether the text describes the getter over a setter of the same noun, or
/// the other way round, like `Get results` over `setResults()`.
fn is_accessor_mixup(text: &str, method_name: &str) -> bool {
    let text = text.strip_suffix('.').unwrap_or(text).to_lowercase();
    let method_name = method_name.to_lowercase();
    let mut words = text.split_whitespace();
    let opposite = match words.next() {
        Some("get" | "gets") => "set",
        Some("set" | "sets") => "get",
        _ => return false,
    };
    let noun: String = words.filter(|word| !matches!(*word, "the" | "a" | "an")).collect();
    !noun.is_empty()
        && method_name
            .strip_prefix(opposite)
            .is_some_and(|method_noun| equal_ignoring_separators(&noun, method_noun))
}

/// Whether the text holds the words of an `onLeadDelete()` handler in any
/// order plus `event`, like `Delete lead event`.
fn is_event_summary(text: &str, method_name: &str) -> bool {
    let Some(event_name) = method_name.strip_prefix("on") else {
        return false;
    };
    if !event_name.starts_with(|first: char| first.is_ascii_uppercase()) {
        return false;
    }
    let mut words = camel_words(text);
    let word_count = words.len();
    words.retain(|word| word != "event");
    if words.is_empty() || words.len() == word_count {
        return false;
    }
    let mut method_words = camel_words(event_name);
    words.sort_unstable();
    method_words.sort_unstable();
    words == method_words
}

/// The lowercased words of a text, `camelCase` ones split.
fn camel_words(text: &str) -> Vec<String> {
    let mut words = vec![String::new()];
    let mut after_lowercase = false;
    for character in text.chars() {
        if !character.is_alphanumeric() || (after_lowercase && character.is_uppercase()) {
            words.push(String::new());
        }
        if character.is_alphanumeric()
            && let Some(word) = words.last_mut()
        {
            word.extend(character.to_lowercase());
        }
        after_lowercase = character.is_lowercase();
    }
    words.retain(|word| !word.is_empty());
    words
}

/// Removes the summary of a property when it only spells its name out, like
/// `File name` over `$filename`. A summary of more lines is kept whole.
fn drop_property_name_summary(comment: &str, property_name: &str) -> (String, bool) {
    let lines = content_lines(comment);
    let is_name_summary = lines
        .first()
        .is_some_and(|line| !line.contains('@') && is_property_name_summary(line, property_name))
        && lines.get(1).is_none_or(|line| line.starts_with('@'));
    if !is_name_summary {
        return (comment.to_string(), false);
    }

    let mut dropped = false;
    drop_lines(comment, |line| {
        let is_summary = !dropped && !strip_scaffolding(line).is_empty();
        dropped |= is_summary;
        is_summary
    })
}

/// Whether the words glued together are the property name, a leading article
/// aside. Other filler words carry meaning here: `To address` is not `$address`.
fn is_property_name_summary(text: &str, property_name: &str) -> bool {
    let text = text.strip_suffix('.').unwrap_or(text);
    let name = property_name.strip_prefix('$').unwrap_or(property_name);
    let words: Vec<&str> = text.split_whitespace().collect();
    if equal_ignoring_separators(&words.concat(), name) {
        return true;
    }
    match words.split_first() {
        Some((first, rest)) if matches!(first.to_lowercase().as_str(), "the" | "a" | "an") => {
            equal_ignoring_separators(&rest.concat(), name)
        }
        _ => false,
    }
}

/// Drops the picked lines, the `/**` and `*/` on them stay.
fn drop_lines(comment: &str, mut drop: impl FnMut(&str) -> bool) -> (String, bool) {
    let mut changed = false;
    let kept: Vec<String> = comment
        .split('\n')
        .filter_map(|line| {
            if !drop(line) {
                return Some(line.to_string());
            }
            changed = true;
            let indent = &line[..line.len() - line.trim_start().len()];
            match (line.trim_start().starts_with("/**"), line.trim_end().ends_with("*/")) {
                (true, true) => Some(format!("{indent}/** */")),
                (true, false) => Some(format!("{indent}/**")),
                (false, true) => Some(format!("{indent}*/")),
                (false, false) => None,
            }
        })
        .collect();
    (kept.join("\n"), changed)
}

/// Whether a prose line glued together restates the method name, with every
/// word kept or with the filler words dropped, the verb maybe in third person.
fn is_name_summary_line(text: &str, method_name: &str) -> bool {
    let text = text.strip_suffix('.').unwrap_or(text);
    let mut full = String::new();
    let mut filtered = String::new();
    let mut word_count = 0;
    for field in text.split_whitespace() {
        word_count += 1;
        full.push_str(field);
        if !is_filler_word(&field.to_lowercase()) {
            filtered.push_str(field);
        }
    }
    if word_count == 0 {
        return false;
    }
    if equal_ignoring_separators(&full, method_name) || equal_ignoring_separators(&filtered, method_name) {
        return true;
    }

    // "Contacts a user" over contactUser()
    let Some(verb) = text.split_whitespace().next().and_then(|word| word.strip_suffix('s')) else {
        return false;
    };
    [full, filtered].iter().any(|summary| {
        summary
            .strip_prefix(verb)
            .and_then(|rest| rest.strip_prefix('s'))
            .is_some_and(|rest| equal_ignoring_separators(&format!("{verb}{rest}"), method_name))
    })
}

fn is_filler_word(word: &str) -> bool {
    matches!(
        word,
        "the" | "a" | "an" | "for" | "of" | "to" | "from" | "in" | "on" | "at" | "by" | "with" | "and" | "above"
    )
}

/// Whether a docblock's only content is the symbol's name, possibly behind a
/// `Class `/`Interface `/`Trait ` word and a trailing dot.
fn is_name_repeat_docblock(comment: &str, symbol_name: &str) -> bool {
    let lines = content_lines(comment);
    lines.len() == 1 && !lines[0].contains('@') && repeats_symbol_name(&lines[0], symbol_name)
}

/// Whether the text is the symbol's name, a `Class ` or `Class representing `
/// ahead of it and a trailing dot aside.
fn repeats_symbol_name(text: &str, symbol_name: &str) -> bool {
    let text = text.strip_suffix('.').unwrap_or(text);
    let text = strip_symbol_prefix(text).trim();
    let text = text.strip_prefix("representing ").unwrap_or(text).trim_start();
    let text = text.strip_prefix('$').unwrap_or(text);

    let name = symbol_name.strip_prefix('$').unwrap_or(symbol_name);
    equal_ignoring_separators(text, name)
}

/// Strips a leading `(?i)(class|interface|trait)\s+`.
fn strip_symbol_prefix(text: &str) -> &str {
    let bytes = text.as_bytes();
    for word in ["class", "interface", "trait"] {
        if bytes.len() > word.len() && bytes[..word.len()].eq_ignore_ascii_case(word.as_bytes()) {
            let end = skip(bytes, word.len(), is_space);
            if end > word.len() {
                return &text[end..];
            }
        }
    }
    text
}

/// Compares two spellings case-insensitively without the `_` and `-` separators.
fn equal_ignoring_separators(left: &str, right: &str) -> bool {
    let strip = |text: &str| -> String {
        text.chars()
            .filter(|&character| character != '_' && character != '-')
            .collect()
    };
    equal_fold(&strip(left), &strip(right))
}

fn equal_fold(left: &str, right: &str) -> bool {
    left.to_lowercase() == right.to_lowercase()
}

/// The variable name, with its `$`, of the first property of a declaration.
fn first_property_name<'a>(node: &StmtPropertyList<'a>) -> Option<&'a str> {
    match node.props.as_deref()?.first()? {
        Node::StmtProperty(property) => match property.var.as_ref()? {
            Node::ExprVariable(variable) => nodeutil::identifier_name(variable.name.as_ref()),
            _ => None,
        },
        _ => None,
    }
}

/// The comment's non-blank lines, comment scaffolding stripped.
fn content_lines(comment: &str) -> Vec<String> {
    comment
        .split('\n')
        .map(strip_scaffolding)
        .filter(|line| !line.is_empty())
        .collect()
}

/// One comment line without its delimiters and the leading `*` of a docblock.
fn strip_scaffolding(line: &str) -> String {
    let trimmed = line.trim();
    let trimmed = trimmed.strip_prefix("//").unwrap_or(trimmed);
    let trimmed = trimmed.strip_prefix("/**").unwrap_or(trimmed);
    let trimmed = trimmed.strip_prefix("/*").unwrap_or(trimmed);
    let trimmed = trimmed.strip_suffix("*/").unwrap_or(trimmed);
    let trimmed = trimmed.strip_prefix('*').unwrap_or(trimmed);
    trimmed.trim().to_string()
}

fn is_space(character: u8) -> bool {
    matches!(character, b' ' | b'\t' | b'\n' | b'\r' | 0x0c)
}

fn is_word(character: u8) -> bool {
    character.is_ascii_alphanumeric() || character == b'_'
}

fn skip(bytes: &[u8], mut index: usize, accept: impl Fn(u8) -> bool) -> usize {
    while index < bytes.len() && accept(bytes[index]) {
        index += 1;
    }
    index
}

#[cfg(test)]
mod tests {
    use super::RemoveUselessComments;
    use rustor_base::testing::assert_rule;

    #[test]
    fn removes_a_phpstorm_header_block_before_a_class() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\n\n/**\n * Created by PhpStorm.\n * User: john\n * Date: 2024-01-01\n */\nclass Invoice\n{\n}\n",
            "<?php\n\nclass Invoice\n{\n}\n",
        );
    }

    #[test]
    fn removes_a_created_by_line_comment() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\n\n// Created by PhpStorm\nclass Invoice\n{\n}\n",
            "<?php\n\nclass Invoice\n{\n}\n",
        );
    }

    #[test]
    fn keeps_the_wrapped_end_of_a_sentence_that_is_the_method_name() {
        let source = "<?php\n\ninterface Driver\n{\n    /**\n     * Refer to the manual for details about available\n     * attributes.\n     *\n     * @param mixed[] $attributes The attributes to set.\n     */\n    public function attributes(array $attributes): void;\n}\n";
        assert_rule(&RemoveUselessComments, source, source);
    }

    #[test]
    fn removes_a_docblock_repeating_the_class_name() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\n\n/** Class Invoice */\nclass Invoice\n{\n}\n",
            "<?php\n\nclass Invoice\n{\n}\n",
        );
    }

    #[test]
    fn removes_a_snake_case_docblock_repeating_the_class_name() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\n\n/**\n * room_reservation_service\n */\nfinal class RoomReservationService\n{\n}\n",
            "<?php\n\nfinal class RoomReservationService\n{\n}\n",
        );
    }

    #[test]
    fn keeps_a_multi_word_description_that_is_not_a_name_repeat() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\n\n/** room reservation service */\nfinal class RoomReservationService\n{\n}\n",
            "<?php\n\n/** room reservation service */\nfinal class RoomReservationService\n{\n}\n",
        );
    }

    #[test]
    fn removes_a_docblock_repeating_the_method_name() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\nclass Invoice\n{\n    /** build */\n    public function build()\n    {\n    }\n}\n",
            "<?php\nclass Invoice\n{\n    public function build()\n    {\n    }\n}\n",
        );
    }

    #[test]
    fn drops_a_method_summary_line_restating_the_name_but_keeps_the_throws_tags() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\nclass Container\n{\n    /**\n     * Get the ScopingService.\n     *\n     * @throws ServiceNotFoundException\n     */\n    protected function getScopingService(): ScopingService\n    {\n    }\n}\n",
            "<?php\nclass Container\n{\n    /**\n     * @throws ServiceNotFoundException\n     */\n    protected function getScopingService(): ScopingService\n    {\n    }\n}\n",
        );
    }

    #[test]
    fn removes_a_summary_whose_filler_word_is_part_of_the_method_name() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\nclass Container\n{\n    /** Get service for user. */\n    public function getServiceForUser()\n    {\n    }\n}\n",
            "<?php\nclass Container\n{\n    public function getServiceForUser()\n    {\n    }\n}\n",
        );
    }

    #[test]
    fn removes_a_method_docblock_that_is_only_a_name_restating_summary() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\nclass Container\n{\n    /** Get the ScopingService. */\n    public function getScopingService()\n    {\n    }\n}\n",
            "<?php\nclass Container\n{\n    public function getScopingService()\n    {\n    }\n}\n",
        );
    }

    #[test]
    fn keeps_a_real_method_description_that_is_not_a_name_repeat() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\nclass Container\n{\n    /**\n     * Get the scoping service for the current tenant.\n     */\n    public function getScopingService()\n    {\n    }\n}\n",
            "<?php\nclass Container\n{\n    /**\n     * Get the scoping service for the current tenant.\n     */\n    public function getScopingService()\n    {\n    }\n}\n",
        );
    }

    #[test]
    fn removes_a_docblock_repeating_the_property_name() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\nclass Invoice\n{\n    /** $count */\n    private $count;\n}\n",
            "<?php\nclass Invoice\n{\n    private $count;\n}\n",
        );
    }

    #[test]
    fn removes_a_property_docblock_spelling_the_name_out() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\nclass Invoice\n{\n    /**\n     * File name\n     */\n    protected string $filename;\n}\n",
            "<?php\nclass Invoice\n{\n    protected string $filename;\n}\n",
        );
    }

    #[test]
    fn removes_a_property_docblock_spelling_the_name_out_with_an_article() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\nclass Invoice\n{\n    /** The current page. */\n    private int $currentPage = 1;\n}\n",
            "<?php\nclass Invoice\n{\n    private int $currentPage = 1;\n}\n",
        );
    }

    #[test]
    fn drops_a_property_name_summary_but_keeps_the_var_tag() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\nclass Invoice\n{\n    /**\n     * Line items\n     * @var list<Item>\n     */\n    private array $lineItems = [];\n}\n",
            "<?php\nclass Invoice\n{\n    /**\n     * @var list<Item>\n     */\n    private array $lineItems = [];\n}\n",
        );
    }

    #[test]
    fn keeps_a_property_description_that_says_more() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\nclass Invoice\n{\n    /**\n     * Number of items per page\n     */\n    private int $itemsPerPage = 10;\n}\n",
            "<?php\nclass Invoice\n{\n    /**\n     * Number of items per page\n     */\n    private int $itemsPerPage = 10;\n}\n",
        );
    }

    #[test]
    fn keeps_a_property_description_with_a_meaningful_filler_word() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\nclass Invoice\n{\n    /**\n     * To address\n     */\n    private string $address;\n}\n",
            "<?php\nclass Invoice\n{\n    /**\n     * To address\n     */\n    private string $address;\n}\n",
        );
    }

    #[test]
    fn keeps_a_property_description_wrapped_over_more_lines() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\nclass Invoice\n{\n    /**\n     * File name\n     * without the extension\n     */\n    protected string $filename;\n}\n",
            "<?php\nclass Invoice\n{\n    /**\n     * File name\n     * without the extension\n     */\n    protected string $filename;\n}\n",
        );
    }

    #[test]
    fn keeps_the_opening_of_a_property_docblock_whose_summary_shares_its_line() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\nclass Invoice\n{\n    /** File name\n     * @var string\n     */\n    protected $filename;\n}\n",
            "<?php\nclass Invoice\n{\n    /**\n     * @var string\n     */\n    protected $filename;\n}\n",
        );
    }

    #[test]
    fn keeps_the_opening_of_a_method_docblock_whose_summary_shares_its_line() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\nclass Invoice\n{\n    /** Get name\n     * @return string\n     */\n    public function getName() {}\n}\n",
            "<?php\nclass Invoice\n{\n    /**\n     * @return string\n     */\n    public function getName() {}\n}\n",
        );
    }

    #[test]
    fn keeps_the_opening_of_a_constructor_docblock_whose_summary_shares_its_line() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\nclass Invoice\n{\n    /** Constructor\n     * @param int $id\n     */\n    public function __construct($id) {}\n}\n",
            "<?php\nclass Invoice\n{\n    /**\n     * @param int $id\n     */\n    public function __construct($id) {}\n}\n",
        );
    }

    #[test]
    fn drops_a_constructor_summary_line_but_keeps_the_param_tags() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\nclass Invoice\n{\n    /**\n     * Constructor\n     * @param EntityManager $em\n     * @param Session $session\n     */\n    public function __construct($em, $session)\n    {\n    }\n}\n",
            "<?php\nclass Invoice\n{\n    /**\n     * @param EntityManager $em\n     * @param Session $session\n     */\n    public function __construct($em, $session)\n    {\n    }\n}\n",
        );
    }

    #[test]
    fn drops_an_ide_class_constructor_summary_line() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\nclass Invoice\n{\n    /**\n     * Invoice constructor.\n     * @param int $id\n     */\n    public function __construct($id)\n    {\n    }\n}\n",
            "<?php\nclass Invoice\n{\n    /**\n     * @param int $id\n     */\n    public function __construct($id)\n    {\n    }\n}\n",
        );
    }

    #[test]
    fn removes_a_constructor_docblock_that_is_only_a_summary_line() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\nclass Invoice\n{\n    /** Constructor */\n    public function __construct()\n    {\n    }\n}\n",
            "<?php\nclass Invoice\n{\n    public function __construct()\n    {\n    }\n}\n",
        );
    }

    #[test]
    fn keeps_a_real_constructor_description() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\nclass Invoice\n{\n    /**\n     * Builds the invoice from a constructor argument.\n     * @param int $id\n     */\n    public function __construct($id)\n    {\n    }\n}\n",
            "<?php\nclass Invoice\n{\n    /**\n     * Builds the invoice from a constructor argument.\n     * @param int $id\n     */\n    public function __construct($id)\n    {\n    }\n}\n",
        );
    }

    #[test]
    fn removes_a_dead_var_this_docblock() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\nclass Invoice\n{\n    public function build()\n    {\n        /** @var Invoice $this */\n        return $this;\n    }\n}\n",
            "<?php\nclass Invoice\n{\n    public function build()\n    {\n        return $this;\n    }\n}\n",
        );
    }

    #[test]
    fn keeps_a_var_this_in_a_script() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\n\n/** @var Setup $this */\n$installer = $this;\n$installer->run();\n",
            "<?php\n\n/** @var Setup $this */\n$installer = $this;\n$installer->run();\n",
        );
    }

    #[test]
    fn keeps_a_var_this_in_a_closure() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\nclass Invoice\n{\n    public function build()\n    {\n        $this->bind(function () {\n            /** @var Container $this */\n            return $this->make();\n        });\n    }\n}\n",
            "<?php\nclass Invoice\n{\n    public function build()\n    {\n        $this->bind(function () {\n            /** @var Container $this */\n            return $this->make();\n        });\n    }\n}\n",
        );
    }

    #[test]
    fn keeps_a_var_this_in_a_trait() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\ntrait BillsItems\n{\n    public function build()\n    {\n        /** @var Invoice $this */\n        return $this->total();\n    }\n}\n",
            "<?php\ntrait BillsItems\n{\n    public function build()\n    {\n        /** @var Invoice $this */\n        return $this->total();\n    }\n}\n",
        );
    }

    #[test]
    fn removes_a_dead_var_this_of_an_anonymous_class_in_a_closure() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\n$build = function () {\n    /** @var Container $this */\n    return new class {\n        public function run()\n        {\n            /** @var Runner $this */\n            return $this;\n        }\n    };\n};\n",
            "<?php\n$build = function () {\n    /** @var Container $this */\n    return new class {\n        public function run()\n        {\n            return $this;\n        }\n    };\n};\n",
        );
    }

    #[test]
    fn drops_only_the_header_lines_from_a_mixed_docblock() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\n\n/**\n * Created by PhpStorm.\n * Builds invoices.\n */\nclass Invoice\n{\n}\n",
            "<?php\n\n/**\n * Builds invoices.\n */\nclass Invoice\n{\n}\n",
        );
    }

    #[test]
    fn keeps_a_real_description() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\n\n/** Builds and stores invoices. */\nclass Invoice\n{\n}\n",
            "<?php\n\n/** Builds and stores invoices. */\nclass Invoice\n{\n}\n",
        );
    }

    #[test]
    fn keeps_array_shape_keys_that_look_like_ide_header_lines() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\nclass Invoice\n{\n    /**\n     * @return array{\n     *          user: array,\n     *          date: string,\n     * }\n     */\n    public function toArray()\n    {\n    }\n}\n",
            "<?php\nclass Invoice\n{\n    /**\n     * @return array{\n     *          user: array,\n     *          date: string,\n     * }\n     */\n    public function toArray()\n    {\n    }\n}\n",
        );
    }

    #[test]
    fn keeps_a_line_comment_starting_with_a_static_call_or_credentials() {
        let code = "<?php\n\n// User::beforeSave() decided with empty(), which is\n// true for the string 0.\n$a = 1;\n\n// user:password for the authority part of a URL\nfunction userinfo()\n{\n    // User::factory(10)->create();\n}\n";
        assert_rule(&RemoveUselessComments, code, code);
    }

    #[test]
    fn keeps_a_var_on_a_real_variable() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\nclass Invoice\n{\n    public function build()\n    {\n        /** @var Invoice $invoice */\n        return $invoice;\n    }\n}\n",
            "<?php\nclass Invoice\n{\n    public function build()\n    {\n        /** @var Invoice $invoice */\n        return $invoice;\n    }\n}\n",
        );
    }

    #[test]
    fn keeps_a_docblock_carrying_a_real_tag() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\nclass Invoice\n{\n    /** @return self */\n    public function build()\n    {\n    }\n}\n",
            "<?php\nclass Invoice\n{\n    /** @return self */\n    public function build()\n    {\n    }\n}\n",
        );
    }

    #[test]
    fn keeps_a_comment_that_is_not_a_name_repeat() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\n\n/** The main entry point. */\nclass Invoice\n{\n}\n",
            "<?php\n\n/** The main entry point. */\nclass Invoice\n{\n}\n",
        );
    }

    #[test]
    fn removes_the_phpstorm_implement_todo() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\nclass Invoice\n{\n    public function run()\n    {\n        // TODO: Implement run() method.\n    }\n}\n",
            "<?php\nclass Invoice\n{\n    public function run()\n    {\n    }\n}\n",
        );
    }

    #[test]
    fn removes_the_phpstorm_stub_todo_trailing_a_statement() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\nclass Invoice\n{\n    public function run()\n    {\n        parent::run(); // TODO: Change the autogenerated stub\n    }\n}\n",
            "<?php\nclass Invoice\n{\n    public function run()\n    {\n        parent::run();\n    }\n}\n",
        );
    }

    #[test]
    fn keeps_a_todo_a_programmer_wrote() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\nclass Invoice\n{\n    public function run()\n    {\n        // TODO: Implement run() method with retries.\n        // TODO: Change the autogenerated stub and test it\n        parent::run();\n    }\n}\n",
            "<?php\nclass Invoice\n{\n    public function run()\n    {\n        // TODO: Implement run() method with retries.\n        // TODO: Change the autogenerated stub and test it\n        parent::run();\n    }\n}\n",
        );
    }

    #[test]
    fn drops_a_class_name_line_but_keeps_the_tags() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\n\n/**\n * Class Invoice\n * @property Item $item\n */\nclass Invoice\n{\n}\n",
            "<?php\n\n/**\n * @property Item $item\n */\nclass Invoice\n{\n}\n",
        );
    }

    #[test]
    fn drops_a_class_name_line_but_keeps_the_description() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\n\n/**\n * Class Invoice\n *\n * Holds the billed items.\n */\nclass Invoice\n{\n}\n",
            "<?php\n\n/**\n * Holds the billed items.\n */\nclass Invoice\n{\n}\n",
        );
    }

    #[test]
    fn drops_a_trait_name_line_below_a_description() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\n\n/**\n * Useful comment here\n *\n * BillsItems\n */\ntrait BillsItems\n{\n}\n",
            "<?php\n\n/**\n * Useful comment here\n */\ntrait BillsItems\n{\n}\n",
        );
    }

    #[test]
    fn keeps_a_class_name_line_within_a_sentence() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\n\n/**\n * Class Invoice\n * is billed monthly, unlike the other\n * Invoice\n */\nclass Invoice\n{\n}\n",
            "<?php\n\n/**\n * Class Invoice\n * is billed monthly, unlike the other\n * Invoice\n */\nclass Invoice\n{\n}\n",
        );
    }

    #[test]
    fn keeps_a_line_naming_another_class() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\n\n/**\n * Class Order\n * @property Item $item\n */\nclass Invoice\n{\n}\n",
            "<?php\n\n/**\n * Class Order\n * @property Item $item\n */\nclass Invoice\n{\n}\n",
        );
    }

    #[test]
    fn removes_a_class_representing_docblock() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\n\n/**\n * Class representing Invoice\n */\nclass Invoice\n{\n}\n",
            "<?php\n\nclass Invoice\n{\n}\n",
        );
    }

    #[test]
    fn removes_the_doctrine_repository_note() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\n\n/**\n * InvoiceRepository\n *\n * This class was generated by the Doctrine ORM. Add your own custom\n * repository methods below.\n */\nclass InvoiceRepository\n{\n}\n",
            "<?php\n\nclass InvoiceRepository\n{\n}\n",
        );
    }

    #[test]
    fn drops_a_summary_with_a_third_person_verb() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\nclass Invoice\n{\n    /**\n     * Contacts a user.\n     *\n     * @return object\n     */\n    public function contactUser()\n    {\n    }\n}\n",
            "<?php\nclass Invoice\n{\n    /**\n     * @return object\n     */\n    public function contactUser()\n    {\n    }\n}\n",
        );
    }

    #[test]
    fn drops_a_getter_summary_above_a_setter() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\nclass Invoice\n{\n    /**\n     * Get results.\n     */\n    public function setResults($results)\n    {\n    }\n}\n",
            "<?php\nclass Invoice\n{\n    public function setResults($results)\n    {\n    }\n}\n",
        );
    }

    #[test]
    fn keeps_a_getter_summary_of_another_noun() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\nclass Invoice\n{\n    /**\n     * Get items.\n     */\n    public function setResults($results)\n    {\n    }\n}\n",
            "<?php\nclass Invoice\n{\n    /**\n     * Get items.\n     */\n    public function setResults($results)\n    {\n    }\n}\n",
        );
    }

    #[test]
    fn drops_an_event_subscriber_summary() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\nclass Invoice\n{\n    /**\n     * Delete lead event\n     *\n     * @param LeadEvent $event\n     */\n    public function onLeadDelete(LeadEvent $event)\n    {\n    }\n}\n",
            "<?php\nclass Invoice\n{\n    /**\n     * @param LeadEvent $event\n     */\n    public function onLeadDelete(LeadEvent $event)\n    {\n    }\n}\n",
        );
    }

    #[test]
    fn keeps_an_event_summary_of_other_words() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\nclass Invoice\n{\n    /**\n     * Send welcome event\n     */\n    public function onLeadDelete(LeadEvent $event)\n    {\n    }\n}\n",
            "<?php\nclass Invoice\n{\n    /**\n     * Send welcome event\n     */\n    public function onLeadDelete(LeadEvent $event)\n    {\n    }\n}\n",
        );
    }

    #[test]
    fn keeps_an_event_summary_above_a_private_method() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\nclass Invoice\n{\n    /**\n     * Delete lead event\n     */\n    private function onLeadDelete(LeadEvent $event)\n    {\n    }\n}\n",
            "<?php\nclass Invoice\n{\n    /**\n     * Delete lead event\n     */\n    private function onLeadDelete(LeadEvent $event)\n    {\n    }\n}\n",
        );
    }

    #[test]
    fn keeps_an_event_summary_above_a_plain_method() {
        assert_rule(
            &RemoveUselessComments,
            "<?php\nclass Invoice\n{\n    /**\n     * Create event\n     */\n    public function create()\n    {\n    }\n}\n",
            "<?php\nclass Invoice\n{\n    /**\n     * Create event\n     */\n    public function create()\n    {\n    }\n}\n",
        );
    }
}
