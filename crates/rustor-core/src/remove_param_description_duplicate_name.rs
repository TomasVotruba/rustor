//! Drops a `@param` description that only repeats the parameter name, ignoring
//! case, whitespace and trailing punctuation: `@param int $leadId Lead ID`
//! becomes `@param int $leadId`.

use php_parser::ast::{Arena, Node};
use php_parser::token::Token;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::{comment_index, function_leading_token_mut, method_leading_token_mut};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::tokens::with_trivia;

/// Strips duplicate `@param` descriptions from function and method docblocks.
#[derive(Default)]
pub struct RemoveParamDescriptionDuplicateName;

impl RemoveParamDescriptionDuplicateName {
    pub fn new() -> Self {
        RemoveParamDescriptionDuplicateName
    }
}

impl Rule for RemoveParamDescriptionDuplicateName {
    fn name(&self) -> &'static str {
        "remove-param-description-duplicate-name"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let carrier = match node {
                Node::StmtClassMethod(method) => method_leading_token_mut(method),
                Node::StmtFunction(function) => function_leading_token_mut(function),
                _ => return true,
            };
            if let Some(carrier) = carrier {
                changed |= remove_duplicate_descriptions(arena, carrier);
            }
            true
        });
        changed
    }
}

fn remove_duplicate_descriptions<'a>(arena: &'a Arena, carrier: &mut &'a Token<'a>) -> bool {
    let Some(free_floating) = carrier.free_floating else {
        return false;
    };
    let Some(doc_index) = comment_index(free_floating) else {
        return false;
    };
    let comment = String::from_utf8_lossy(free_floating[doc_index].bytes());
    let Some(new_value) = strip_duplicate_descriptions(&comment) else {
        return false;
    };
    let mut trivia = free_floating.to_vec();
    let value: &'a str = arena.alloc_str(&new_value);
    trivia[doc_index].value = Some(value.as_bytes());
    let trivia: &'a [Token<'a>] = arena.alloc_slice_copy(&trivia);
    *carrier = with_trivia(arena, carrier, Some(trivia));
    true
}

/// Removes the description from every `@param` line restating the variable
/// name, returning the new docblock when it changed.
fn strip_duplicate_descriptions(comment: &str) -> Option<String> {
    let mut changed = false;
    let lines: Vec<String> = comment
        .split('\n')
        .map(|line| match match_param_line(line) {
            Some((keep_end, variable_name, description, trailing_start))
                if description_duplicates_name(description, variable_name) =>
            {
                changed = true;
                format!("{}{}", &line[..keep_end], &line[trailing_start..])
            }
            _ => line.to_string(),
        })
        .collect();
    changed.then(|| lines.join("\n"))
}

/// Matches `^(\s*(?:/\*\*|\*)?\s*@param\s+[^\s$]\S*\s+(\$\w+))\s+(\S.*?)(\s*(?:\*/)?\s*)$`,
/// returning the end of the kept prefix, the variable name, the description
/// and the start of the trailing comment scaffolding.
fn match_param_line(line: &str) -> Option<(usize, &str, &str, usize)> {
    let bytes = line.as_bytes();
    let skip_space = |mut index: usize| {
        while index < bytes.len() && is_space(bytes[index]) {
            index += 1;
        }
        index
    };
    let mut index = skip_space(0);
    if bytes[index..].starts_with(b"/**") {
        index += 3;
    } else if bytes[index..].starts_with(b"*") {
        index += 1;
    }
    index = skip_space(index);
    if !bytes[index..].starts_with(b"@param") {
        return None;
    }
    index += "@param".len();
    let after_tag = skip_space(index);
    if after_tag == index {
        return None;
    }
    index = after_tag;
    if index >= bytes.len() || bytes[index] == b'$' {
        return None;
    }
    while index < bytes.len() && !is_space(bytes[index]) {
        index += 1;
    }
    let after_type = skip_space(index);
    if after_type == index || after_type >= bytes.len() || bytes[after_type] != b'$' {
        return None;
    }
    let variable_start = after_type;
    index = variable_start + 1;
    while index < bytes.len() && (bytes[index].is_ascii_alphanumeric() || bytes[index] == b'_') {
        index += 1;
    }
    if index == variable_start + 1 {
        return None;
    }
    let keep_end = index;
    let description_start = skip_space(index);
    if description_start == index || description_start >= bytes.len() {
        return None;
    }
    // the shortest description leaving only `\s*(?:\*/)?\s*` behind
    let trailing_start = (description_start + 1..=bytes.len())
        .filter(|&end| line.is_char_boundary(end))
        .find(|&end| is_trailing(&bytes[end..]))?;
    Some((
        keep_end,
        &line[variable_start..keep_end],
        &line[description_start..trailing_start],
        trailing_start,
    ))
}

/// Whether the text is `\s*(?:\*/)?\s*`.
fn is_trailing(text: &[u8]) -> bool {
    let start = text.iter().position(|&byte| !is_space(byte)).unwrap_or(text.len());
    let rest = text[start..].strip_prefix(b"*/").unwrap_or(&text[start..]);
    rest.iter().all(|&byte| is_space(byte))
}

/// RE2's `\s`.
fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\x0c' | b'\r')
}

/// Whether the description is just the variable name reworded, ignoring case,
/// whitespace and trailing punctuation.
fn description_duplicates_name(description: &str, variable_name: &str) -> bool {
    let name = variable_name.strip_prefix('$').unwrap_or(variable_name);
    let normalized: String = description.trim_end_matches(['.', '!']).split_whitespace().collect();
    normalized.to_lowercase() == name.to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::RemoveParamDescriptionDuplicateName;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveParamDescriptionDuplicateName::new(), source, expected);
    }

    #[test]
    fn drops_a_description_that_duplicates_the_variable_name() {
        check(
            "<?php
class Service
{
    /**
     * @param int|string $leadId Lead ID
     */
    public function find($leadId)
    {
    }
}",
            "<?php
class Service
{
    /**
     * @param int|string $leadId
     */
    public function find($leadId)
    {
    }
}",
        );
    }

    #[test]
    fn ignores_case_and_trailing_punctuation() {
        check(
            "<?php
class Service
{
    /**
     * @param int $userId User Id.
     */
    public function find($userId)
    {
    }
}",
            "<?php
class Service
{
    /**
     * @param int $userId
     */
    public function find($userId)
    {
    }
}",
        );
    }

    #[test]
    fn keeps_a_real_description() {
        check(
            "<?php
class Service
{
    /**
     * @param int $id Numeric identifier of the record
     */
    public function find($id)
    {
    }
}",
            "<?php
class Service
{
    /**
     * @param int $id Numeric identifier of the record
     */
    public function find($id)
    {
    }
}",
        );
    }

    #[test]
    fn drops_only_the_duplicate_line_keeps_the_other() {
        check(
            "<?php
class Service
{
    /**
     * @param int $leadId Lead ID
     * @param string $name Full name of the person
     */
    public function find($leadId, $name)
    {
    }
}",
            "<?php
class Service
{
    /**
     * @param int $leadId
     * @param string $name Full name of the person
     */
    public function find($leadId, $name)
    {
    }
}",
        );
    }

    #[test]
    fn reaches_a_docblock_ahead_of_a_method_attribute() {
        check(
            "<?php
class Controller
{
    /**
     * @param int $leadId Lead ID
     */
    #[Route('/contact/{leadId}')]
    public function send($leadId)
    {
    }
}",
            "<?php
class Controller
{
    /**
     * @param int $leadId
     */
    #[Route('/contact/{leadId}')]
    public function send($leadId)
    {
    }
}",
        );
    }

    #[test]
    fn handles_a_plain_function_docblock() {
        check(
            "<?php
/**
 * @param string $userName User name
 */
function find($userName)
{
}",
            "<?php
/**
 * @param string $userName
 */
function find($userName)
{
}",
        );
    }
}
