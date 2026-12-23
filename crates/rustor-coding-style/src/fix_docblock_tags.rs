//! Repairs common malformations of a docblock's `@param`, `@return` and `@var`
//! tags: plural typos, `@type` to `@var`, a stray `&` or variable name. The type
//! text itself is left alone.

use php_parser::ast::{Arena, Node};
use php_parser::token::Token;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::commentwalk::{self, Edit};
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::nodeutil;
use rustor_base::rule::internal::nodewalk;
use rustor_base::rule::internal::tokens;

/// Repairs malformed `@param`, `@return` and `@var` tags.
pub struct FixDocblockTags;

impl Rule for FixDocblockTags {
    fn name(&self) -> &'static str {
        "fix-docblock-tags"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        commentwalk::edit(arena, root, &mut |comment| {
            let edit = normalize_tags(comment);
            changed |= !matches!(edit, Edit::Keep);
            edit
        });

        nodewalk::inspect_mut(root, &mut |node| {
            match node {
                Node::StmtClassMethod(method) => {
                    let names = parameter_names(method.params.as_deref().unwrap_or_default());
                    changed |= add_missing_param_names(arena, docblock::leading_token_mut(method), names);
                }
                Node::StmtFunction(function) => {
                    let names = parameter_names(function.params.as_deref().unwrap_or_default());
                    changed |= add_missing_param_names(arena, docblock::function_leading_token_mut(function), names);
                }
                Node::StmtPropertyList(property) => {
                    changed |= drop_property_var_name(arena, docblock::property_leading_token_mut(property));
                }
                _ => {}
            }
            true
        });
        changed
    }
}

/// Applies the context-free tag fixes to one comment, line by line.
fn normalize_tags(comment: &str) -> Edit {
    let mut changed = false;
    let lines: Vec<String> = comment
        .split('\n')
        .map(|line| {
            let mut fixed = replace_plural_tags(line);
            fixed = replace_type_tag(&fixed);
            fixed = strip_param_reference(&fixed);
            if let Some(stripped) = strip_trailing_name(&fixed, "@return") {
                fixed = stripped;
            }
            if fixed != line {
                changed = true;
            }
            fixed
        })
        .collect();

    if changed {
        Edit::Rewrite(lines.join("\n"))
    } else {
        Edit::Keep
    }
}

/// Fills the variable name into each nameless `@param` line from the matching
/// parameter, only when the docblock lists exactly one `@param` per parameter.
fn add_missing_param_names<'a>(
    arena: &'a Arena,
    carrier: Option<&mut &'a Token<'a>>,
    names: Option<Vec<&str>>,
) -> bool {
    let Some(carrier) = carrier else {
        return false;
    };
    let Some((doc_index, comment)) = docblock::doc_comment(Some(carrier)) else {
        return false;
    };
    let Some(names) = names.filter(|names| !names.is_empty()) else {
        return false;
    };

    let mut lines: Vec<String> = comment.split('\n').map(str::to_string).collect();
    let param_line_indexes: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| has_param_tag(line))
        .map(|(index, _)| index)
        .collect();
    if param_line_indexes.len() != names.len() {
        return false;
    }

    let mut changed = false;
    for (position, &line_index) in param_line_indexes.iter().enumerate() {
        let Some((prefix, type_text, trailing)) = split_nameless_param(&lines[line_index]) else {
            continue;
        };
        // an array shape or generic runs on to the following lines, where the name sits
        if type_text.contains(['{', '}', '<', '>', '(', ')', ',']) {
            continue;
        }
        lines[line_index] = format!("{prefix}{type_text} {}{trailing}", names[position]);
        changed = true;
    }

    if changed {
        set_doc_value(arena, carrier, doc_index, &lines.join("\n"));
    }
    changed
}

/// Removes the variable name from a property's `@var <type> $name` line.
fn drop_property_var_name<'a>(arena: &'a Arena, carrier: Option<&mut &'a Token<'a>>) -> bool {
    let Some(carrier) = carrier else {
        return false;
    };
    let Some((doc_index, comment)) = docblock::doc_comment(Some(carrier)) else {
        return false;
    };

    let mut changed = false;
    let lines: Vec<String> = comment
        .split('\n')
        .map(|line| match strip_trailing_name(line, "@var") {
            Some(fixed) if fixed != line => {
                changed = true;
                fixed
            }
            _ => line.to_string(),
        })
        .collect();

    if changed {
        set_doc_value(arena, carrier, doc_index, &lines.join("\n"));
    }
    changed
}

fn set_doc_value<'a>(arena: &'a Arena, carrier: &mut &'a Token<'a>, doc_index: usize, value: &str) {
    let mut trivia = carrier.free_floating.unwrap_or_default().to_vec();
    let Some(doc) = trivia.get_mut(doc_index) else {
        return;
    };
    *doc = *tokens::with_value(arena, doc, value);
    *carrier = tokens::with_trivia(arena, carrier, Some(arena.alloc_slice_copy(&trivia)));
}

/// Each parameter's variable name with its `$`, or none when any parameter is
/// not a plainly named one.
fn parameter_names<'a>(params: &[Node<'a>]) -> Option<Vec<&'a str>> {
    params
        .iter()
        .map(|param| match param {
            Node::Parameter(parameter) => match parameter.var.as_ref() {
                Some(Node::ExprVariable(variable)) => nodeutil::identifier_name(variable.name.as_ref()),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

fn is_space(character: u8) -> bool {
    matches!(character, b' ' | b'\t' | b'\n' | b'\r' | 0x0c)
}

fn is_word(character: u8) -> bool {
    character.is_ascii_alphanumeric() || character == b'_'
}

/// Whether a word boundary follows the byte at index.
fn word_ends_at(bytes: &[u8], index: usize) -> bool {
    bytes.get(index).is_none_or(|&character| !is_word(character))
}

/// End of the run starting at index whose bytes satisfy accept.
fn run_end(bytes: &[u8], index: usize, accept: impl Fn(u8) -> bool) -> usize {
    let mut end = index;
    while end < bytes.len() && accept(bytes[end]) {
        end += 1;
    }
    end
}

/// Rewrites `@params`, `@returns` and `@vars` to the singular tag.
fn replace_plural_tags(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut fixed = String::with_capacity(line.len());
    let mut start = 0;
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'@' {
            let found = ["param", "return", "var"].into_iter().find(|tag| {
                let end = index + 1 + tag.len();
                line[index + 1..].starts_with(tag) && bytes.get(end) == Some(&b's') && word_ends_at(bytes, end + 1)
            });
            if let Some(tag) = found {
                fixed.push_str(&line[start..index]);
                fixed.push('@');
                fixed.push_str(tag);
                index += 1 + tag.len() + 1;
                start = index;
                continue;
            }
        }
        index += 1;
    }
    fixed.push_str(&line[start..]);
    fixed
}

/// Rewrites the non-standard `@type` tag to `@var`.
fn replace_type_tag(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut fixed = String::with_capacity(line.len());
    let mut start = 0;
    let mut index = 0;
    while let Some(offset) = line[index..].find("@type") {
        let at = index + offset;
        let end = at + "@type".len();
        if word_ends_at(bytes, end) {
            fixed.push_str(&line[start..at]);
            fixed.push_str("@var");
            start = end;
        }
        index = end;
    }
    fixed.push_str(&line[start..]);
    fixed
}

/// Drops a `&` written directly before the variable of a `@param` line.
fn strip_param_reference(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut fixed = String::with_capacity(line.len());
    let mut start = 0;
    let mut index = 0;
    while let Some(offset) = line[index..].find("@param") {
        let at = index + offset;
        match match_param_reference(bytes, at) {
            Some((ampersand, end)) => {
                fixed.push_str(&line[start..ampersand]);
                start = ampersand + 1;
                index = end;
            }
            None => index = at + 1,
        }
    }
    fixed.push_str(&line[start..]);
    fixed
}

/// Position of the `&` and the end of a `@param <type> &$name` match at index.
fn match_param_reference(bytes: &[u8], at: usize) -> Option<(usize, usize)> {
    let tag_end = at + "@param".len();
    let type_start = run_end(bytes, tag_end, is_space);
    let type_end = run_end(bytes, type_start, |character| !is_space(character));
    let ampersand = run_end(bytes, type_end, is_space);
    if type_start == tag_end || type_end == type_start || ampersand == type_end {
        return None;
    }
    if bytes.get(ampersand) != Some(&b'&') || bytes.get(ampersand + 1) != Some(&b'$') {
        return None;
    }
    let end = run_end(bytes, ampersand + 2, is_word);
    (end > ampersand + 2).then_some((ampersand, end))
}

/// The line without the `$name` ending a `<tag> <type> $name` line, keeping a
/// single-line docblock's closing `*/`.
fn strip_trailing_name(line: &str, tag: &str) -> Option<String> {
    let mut index = 0;
    while let Some(offset) = line[index..].find(tag) {
        let at = index + offset;
        if let Some((type_end, closer)) = match_trailing_name(line, at + tag.len()) {
            return Some(format!("{}{closer}", &line[..type_end]));
        }
        index = at + 1;
    }
    None
}

/// End of the type and the kept closer of a ` <type> $name` tail at index.
fn match_trailing_name(line: &str, tag_end: usize) -> Option<(usize, &str)> {
    let bytes = line.as_bytes();
    let type_start = run_end(bytes, tag_end, is_space);
    let type_end = run_end(bytes, type_start, |character| !is_space(character));
    let dollar = run_end(bytes, type_end, is_space);
    if type_start == tag_end || type_end == type_start || dollar == type_end || bytes.get(dollar) != Some(&b'$') {
        return None;
    }
    let name_end = run_end(bytes, dollar + 1, is_word);
    if name_end == dollar + 1 {
        return None;
    }

    let rest = &line[name_end..];
    let closer_start = run_end(rest.as_bytes(), 0, is_space);
    if rest[closer_start..].starts_with("*/") {
        let closer_end = closer_start + 2;
        if run_end(rest.as_bytes(), closer_end, is_space) == rest.len() {
            return Some((type_end, &rest[..closer_end]));
        }
    }
    (closer_start == rest.len()).then_some((type_end, ""))
}

/// Whether the line carries a `@param` tag.
fn has_param_tag(line: &str) -> bool {
    let bytes = line.as_bytes();
    line.match_indices("@param")
        .any(|(at, tag)| word_ends_at(bytes, at + tag.len()))
}

/// Prefix up to the type, the type and trailing whitespace of a `@param <type>`
/// line naming no variable and carrying no description.
fn split_nameless_param(line: &str) -> Option<(&str, &str, &str)> {
    let bytes = line.as_bytes();
    let mut index = run_end(bytes, 0, is_space);
    if bytes.get(index) == Some(&b'*') {
        index += 1;
    }
    index = run_end(bytes, index, is_space);
    if !line[index..].starts_with("@param") {
        return None;
    }
    let tag_end = index + "@param".len();
    let type_start = run_end(bytes, tag_end, is_space);
    if type_start == tag_end {
        return None;
    }
    let type_end = run_end(bytes, type_start, |character| !is_space(character));
    if type_end == type_start || bytes[type_start] == b'$' {
        return None;
    }
    if run_end(bytes, type_end, is_space) != bytes.len() {
        return None;
    }
    Some((&line[..type_start], &line[type_start..type_end], &line[type_end..]))
}

#[cfg(test)]
mod tests {
    use super::FixDocblockTags;
    use rustor_base::testing::assert_rule;

    #[test]
    fn fixes_the_returns_plural_typo() {
        assert_rule(
            &FixDocblockTags,
            "<?php\n/**\n * @returns int\n */\nfunction f() {}",
            "<?php\n/**\n * @return int\n */\nfunction f() {}",
        );
    }

    #[test]
    fn fixes_the_vars_plural_typo() {
        assert_rule(
            &FixDocblockTags,
            "<?php\n/**\n * @vars int $x\n */\nfunction f() {}",
            "<?php\n/**\n * @var int $x\n */\nfunction f() {}",
        );
    }

    #[test]
    fn rewrites_type_to_var() {
        assert_rule(
            &FixDocblockTags,
            "<?php\n/**\n * @type Foo $config\n */\nfunction f() {}",
            "<?php\n/**\n * @var Foo $config\n */\nfunction f() {}",
        );
    }

    #[test]
    fn strips_a_param_reference_ampersand() {
        assert_rule(
            &FixDocblockTags,
            "<?php\n/**\n * @param Bar &$bar\n */\nfunction f($bar) {}",
            "<?php\n/**\n * @param Bar $bar\n */\nfunction f($bar) {}",
        );
    }

    #[test]
    fn keeps_a_description_after_a_param_reference() {
        assert_rule(
            &FixDocblockTags,
            "<?php\n/**\n * @param Bar &$bar the bar\n */\nfunction f($bar) {}",
            "<?php\n/**\n * @param Bar $bar the bar\n */\nfunction f($bar) {}",
        );
    }

    #[test]
    fn drops_a_superfluous_return_name() {
        assert_rule(
            &FixDocblockTags,
            "<?php\n/**\n * @return int $count\n */\nfunction f() {}",
            "<?php\n/**\n * @return int\n */\nfunction f() {}",
        );
    }

    #[test]
    fn keeps_return_this() {
        assert_rule(
            &FixDocblockTags,
            "<?php\n/**\n * @return $this\n */\nfunction f() {}",
            "<?php\n/**\n * @return $this\n */\nfunction f() {}",
        );
    }

    #[test]
    fn keeps_a_return_description() {
        assert_rule(
            &FixDocblockTags,
            "<?php\n/**\n * @return int the total count\n */\nfunction f() {}",
            "<?php\n/**\n * @return int the total count\n */\nfunction f() {}",
        );
    }

    #[test]
    fn adds_a_missing_param_name_from_the_signature() {
        assert_rule(
            &FixDocblockTags,
            "<?php\nclass A {\n    /**\n     * @param string\n     */\n    public function run(string $name) {}\n}",
            "<?php\nclass A {\n    /**\n     * @param string $name\n     */\n    public function run(string $name) {}\n}",
        );
    }

    #[test]
    fn adds_a_missing_param_name_positionally() {
        assert_rule(
            &FixDocblockTags,
            "<?php\nclass A {\n    /**\n     * @param string $a\n     * @param int\n     */\n    public function run(string $a, int $b) {}\n}",
            "<?php\nclass A {\n    /**\n     * @param string $a\n     * @param int $b\n     */\n    public function run(string $a, int $b) {}\n}",
        );
    }

    #[test]
    fn adds_a_missing_param_name_on_a_free_function() {
        assert_rule(
            &FixDocblockTags,
            "<?php\n/**\n * @param string\n */\nfunction run(string $name) {}",
            "<?php\n/**\n * @param string $name\n */\nfunction run(string $name) {}",
        );
    }

    #[test]
    fn leaves_a_param_when_the_tag_count_differs() {
        assert_rule(
            &FixDocblockTags,
            "<?php\nclass A {\n    /**\n     * @param string\n     */\n    public function run(string $a, int $b) {}\n}",
            "<?php\nclass A {\n    /**\n     * @param string\n     */\n    public function run(string $a, int $b) {}\n}",
        );
    }

    #[test]
    fn leaves_a_multi_line_array_shape_param_whose_name_sits_on_the_closing_line() {
        assert_rule(
            &FixDocblockTags,
            "<?php\nclass A {\n    /**\n     * @param array{\n     *   id?: int,\n     * } $config\n     */\n    public function run(array $config) {}\n}",
            "<?php\nclass A {\n    /**\n     * @param array{\n     *   id?: int,\n     * } $config\n     */\n    public function run(array $config) {}\n}",
        );
    }

    #[test]
    fn leaves_a_nameless_param_without_a_type() {
        assert_rule(
            &FixDocblockTags,
            "<?php\nclass A {\n    /**\n     * @param $value\n     */\n    public function run($value) {}\n}",
            "<?php\nclass A {\n    /**\n     * @param $value\n     */\n    public function run($value) {}\n}",
        );
    }

    #[test]
    fn drops_a_superfluous_property_var_name() {
        assert_rule(
            &FixDocblockTags,
            "<?php\nclass A {\n    /**\n     * @var int $count\n     */\n    private $count = 0;\n}",
            "<?php\nclass A {\n    /**\n     * @var int\n     */\n    private $count = 0;\n}",
        );
    }

    #[test]
    fn keeps_an_inline_var_name_on_a_local_variable() {
        assert_rule(
            &FixDocblockTags,
            "<?php\nfunction f() {\n    /** @var Foo $x */\n    $x = make();\n    return $x;\n}",
            "<?php\nfunction f() {\n    /** @var Foo $x */\n    $x = make();\n    return $x;\n}",
        );
    }

    #[test]
    fn keeps_a_property_var_description() {
        assert_rule(
            &FixDocblockTags,
            "<?php\nclass A {\n    /**\n     * @var int the running count\n     */\n    private $count = 0;\n}",
            "<?php\nclass A {\n    /**\n     * @var int the running count\n     */\n    private $count = 0;\n}",
        );
    }

    #[test]
    fn leaves_a_correct_docblock_untouched() {
        assert_rule(
            &FixDocblockTags,
            "<?php\n/**\n * @param int $a\n * @return string\n */\nfunction f(int $a) {}",
            "<?php\n/**\n * @param int $a\n * @return string\n */\nfunction f(int $a) {}",
        );
    }
}
