//! Completes a nameless `@var` docblock sitting directly above a `foreach` with
//! the loop's value variable, so `/** @var InvoiceItem */` above
//! `foreach ($items as $item)` becomes `/** @var InvoiceItem $item */`.
//! A type reading as a collection - `Item[]`, `array<...>`, `iterable` -
//! describes the iterated expression, so it is left alone.

use php_parser::ast::Node;
use php_parser::token::TokenId;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::nodeutil;
use rustor_base::rule::internal::nodewalk;

/// Class names describing the iterated expression even without generics.
const COLLECTION_TYPE_NAMES: [&str; 12] = [
    "array",
    "iterable",
    "list",
    "non-empty-array",
    "non-empty-list",
    "traversable",
    "iterator",
    "iteratoraggregate",
    "generator",
    "collection",
    "arraycollection",
    "arrayiterator",
];

/// Names the `@var` tag sitting above each foreach.
pub struct AddForeachVarTagVariableName;

impl Rule for AddForeachVarTagVariableName {
    fn name(&self) -> &'static str {
        "add-foreach-var-tag-variable-name"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            let Node::StmtForeach(foreach) = node else {
                return true;
            };
            // a by-reference value binds differently, a list() value has no single name
            if foreach.ampersand_tkn.is_some() {
                return true;
            }
            let Some(foreach_tkn) = foreach.foreach_tkn.as_mut() else {
                return true;
            };
            let Some(Node::ExprVariable(variable)) = foreach.var.as_ref() else {
                return true;
            };
            let Some(Node::Identifier(identifier)) = variable.name.as_ref() else {
                return true;
            };
            let free_floating = foreach_tkn.free_floating.unwrap_or_default();
            let Some(doc_index) = docblock::comment_index(free_floating) else {
                return true;
            };
            if free_floating[doc_index + 1..]
                .iter()
                .any(|trivia| trivia.id != TokenId::T_WHITESPACE)
            {
                return true;
            }
            let comment = nodeutil::text(free_floating[doc_index].value);
            if let Some(new_value) = add_variable_name(comment, nodeutil::text(identifier.value)) {
                docblock::update(arena, foreach_tkn, doc_index, &new_value);
                changed = true;
            }
            true
        });
        changed
    }
}

/// Appends the variable to the docblock's sole nameless `@var` line. A
/// docblock with any other content, or more than one `@var`, is left alone.
fn add_variable_name(comment: &str, variable_name: &str) -> Option<String> {
    if count_var_tags(comment) != 1 {
        return None;
    }
    let mut lines: Vec<String> = comment.split('\n').map(str::to_string).collect();
    let mut var_line = None;
    for (index, line) in lines.iter().enumerate() {
        if let Some(parts) = nameless_var_line(line) {
            var_line = Some((index, parts));
            continue;
        }
        if !is_scaffolding_line(line) {
            return None;
        }
    }
    let (index, (head, type_text, tail)) = var_line?;
    if describes_collection(&type_text) {
        return None;
    }
    lines[index] = format!("{head}{type_text} {variable_name}{tail}");
    Some(lines.join("\n"))
}

/// Counts `@var` tags followed by a word boundary, stopping at two.
fn count_var_tags(comment: &str) -> usize {
    let bytes = comment.as_bytes();
    let mut count = 0;
    let mut start = 0;
    while count < 2
        && let Some(offset) = comment[start..].find("@var")
    {
        let end = start + offset + 4;
        if bytes
            .get(end)
            .is_none_or(|&next| !(next.is_ascii_alphanumeric() || next == b'_'))
        {
            count += 1;
        }
        start = end;
    }
    count
}

/// Splits a `@var` line ending right after its type into the text ahead of
/// the type, the type and the closing scaffolding, as Go's
/// `^(\s*(?:/\*\*|\*)?\s*@var\s+)([^\s$]\S*?)(\s*(?:\*/)?\s*)$` does.
fn nameless_var_line(line: &str) -> Option<(String, String, String)> {
    let rest = line.trim_start_matches(is_space);
    let rest = rest
        .strip_prefix("/**")
        .or_else(|| rest.strip_prefix('*'))
        .unwrap_or(rest);
    let rest = rest.trim_start_matches(is_space).strip_prefix("@var")?;
    let after_tag = rest.trim_start_matches(is_space);
    if after_tag.len() == rest.len() || after_tag.is_empty() || after_tag.starts_with('$') {
        return None;
    }
    let head_len = line.len() - after_tag.len();
    let region_len = after_tag.find(is_space).unwrap_or(after_tag.len());
    let (region, remainder) = after_tag.split_at(region_len);

    // the lazy type leaves a trailing `*/` to the closing scaffolding
    let type_len = if region.len() > 2 && region.ends_with("*/") && remainder.chars().all(is_space) {
        region.len() - 2
    } else if is_closing_scaffolding(remainder) {
        region.len()
    } else {
        return None;
    };
    Some((
        line[..head_len].to_string(),
        after_tag[..type_len].to_string(),
        after_tag[type_len..].to_string(),
    ))
}

/// Whether text is whitespace with an optional `*/` in it.
fn is_closing_scaffolding(text: &str) -> bool {
    let rest = text.trim_start_matches(is_space);
    rest.strip_prefix("*/").unwrap_or(rest).chars().all(is_space)
}

/// Whitespace as Go's regular expressions read `\s`.
fn is_space(character: char) -> bool {
    matches!(character, ' ' | '\t' | '\n' | '\x0C' | '\r')
}

/// Whether a docblock line holds nothing beyond the `/**`, `*/` and `*` markers.
fn is_scaffolding_line(line: &str) -> bool {
    let trimmed = line.trim();
    let trimmed = trimmed.strip_prefix("/**").unwrap_or(trimmed);
    let trimmed = trimmed.strip_suffix("*/").unwrap_or(trimmed).trim();
    let trimmed = trimmed.strip_prefix('*').unwrap_or(trimmed);
    trimmed.trim().is_empty()
}

/// Whether any union member reads as something to iterate over rather than a
/// single value. Generics, shapes and brackets always count.
fn describes_collection(type_text: &str) -> bool {
    if type_text.contains(['<', '>', '{', '}', '(', ')', '[', ']']) {
        return true;
    }
    let members = type_text.strip_prefix('?').unwrap_or(type_text);
    members.split('|').any(|member| {
        let lowered = member.strip_prefix('\\').unwrap_or(member).to_lowercase();
        let short = lowered.rsplit('\\').next().unwrap_or_default();
        COLLECTION_TYPE_NAMES.contains(&short)
    })
}

#[cfg(test)]
mod tests {
    use super::AddForeachVarTagVariableName;
    use rustor_base::testing::assert_rule;

    #[test]
    fn names_a_one_line_var_tag_from_the_foreach_value() {
        assert_rule(
            &AddForeachVarTagVariableName,
            r#"<?php
class InvoiceController
{
    public function show($items)
    {
        /** @var InvoiceItem */
        foreach ($items as $item) {
        }
    }
}"#,
            r#"<?php
class InvoiceController
{
    public function show($items)
    {
        /** @var InvoiceItem $item */
        foreach ($items as $item) {
        }
    }
}"#,
        );
    }

    #[test]
    fn names_a_var_tag_spread_over_several_lines() {
        assert_rule(
            &AddForeachVarTagVariableName,
            r#"<?php
class InvoiceController
{
    public function show($items)
    {
        /**
         * @var RoomReservation
         */
        foreach ($items as $reservation) {
        }
    }
}"#,
            r#"<?php
class InvoiceController
{
    public function show($items)
    {
        /**
         * @var RoomReservation $reservation
         */
        foreach ($items as $reservation) {
        }
    }
}"#,
        );
    }

    #[test]
    fn names_the_value_of_a_key_value_foreach() {
        assert_rule(
            &AddForeachVarTagVariableName,
            r#"<?php
class InvoiceController
{
    public function show($items)
    {
        /** @var InvoiceItem */
        foreach ($items as $key => $item) {
        }
    }
}"#,
            r#"<?php
class InvoiceController
{
    public function show($items)
    {
        /** @var InvoiceItem $item */
        foreach ($items as $key => $item) {
        }
    }
}"#,
        );
    }

    #[test]
    fn names_a_union_and_a_fully_qualified_type() {
        assert_rule(
            &AddForeachVarTagVariableName,
            r#"<?php
class InvoiceController
{
    public function show($items)
    {
        /** @var InvoiceItem|null */
        foreach ($items as $item) {
        }

        /** @var \App\Entity\InvoiceItem */
        foreach ($items as $entity) {
        }
    }
}"#,
            r#"<?php
class InvoiceController
{
    public function show($items)
    {
        /** @var InvoiceItem|null $item */
        foreach ($items as $item) {
        }

        /** @var \App\Entity\InvoiceItem $entity */
        foreach ($items as $entity) {
        }
    }
}"#,
        );
    }

    #[test]
    fn names_the_alternative_foreach_syntax() {
        assert_rule(
            &AddForeachVarTagVariableName,
            r#"<?php
class InvoiceController
{
    public function show($items)
    {
        /** @var InvoiceItem */
        foreach ($items as $item):
        endforeach;
    }
}"#,
            r#"<?php
class InvoiceController
{
    public function show($items)
    {
        /** @var InvoiceItem $item */
        foreach ($items as $item):
        endforeach;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_type_describing_the_iterated_expression() {
        assert_rule(
            &AddForeachVarTagVariableName,
            r#"<?php
class InvoiceController
{
    public function show($items)
    {
        /** @var InvoiceItem[] */
        foreach ($items as $item) {
        }

        /** @var array<int, InvoiceItem> */
        foreach ($items as $item) {
        }

        /** @var Collection<int, InvoiceItem> */
        foreach ($items as $item) {
        }

        /** @var iterable */
        foreach ($items as $item) {
        }

        /** @var \Doctrine\Common\Collections\ArrayCollection */
        foreach ($items as $item) {
        }
    }
}"#,
            r#"<?php
class InvoiceController
{
    public function show($items)
    {
        /** @var InvoiceItem[] */
        foreach ($items as $item) {
        }

        /** @var array<int, InvoiceItem> */
        foreach ($items as $item) {
        }

        /** @var Collection<int, InvoiceItem> */
        foreach ($items as $item) {
        }

        /** @var iterable */
        foreach ($items as $item) {
        }

        /** @var \Doctrine\Common\Collections\ArrayCollection */
        foreach ($items as $item) {
        }
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_docblock_with_more_than_one_var_tag() {
        assert_rule(
            &AddForeachVarTagVariableName,
            r#"<?php
class InvoiceController
{
    public function show($items)
    {
        /**
         * @var InvoiceItem
         * @var Invoice
         */
        foreach ($items as $item) {
        }
    }
}"#,
            r#"<?php
class InvoiceController
{
    public function show($items)
    {
        /**
         * @var InvoiceItem
         * @var Invoice
         */
        foreach ($items as $item) {
        }
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_docblock_carrying_other_content() {
        assert_rule(
            &AddForeachVarTagVariableName,
            r#"<?php
class InvoiceController
{
    public function show($items)
    {
        /**
         * Items of the invoice.
         *
         * @var InvoiceItem
         */
        foreach ($items as $item) {
        }
    }
}"#,
            r#"<?php
class InvoiceController
{
    public function show($items)
    {
        /**
         * Items of the invoice.
         *
         * @var InvoiceItem
         */
        foreach ($items as $item) {
        }
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_var_tag_that_already_names_a_variable() {
        assert_rule(
            &AddForeachVarTagVariableName,
            r#"<?php
class InvoiceController
{
    public function show($items)
    {
        /** @var InvoiceItem $item */
        foreach ($items as $item) {
        }
    }
}"#,
            r#"<?php
class InvoiceController
{
    public function show($items)
    {
        /** @var InvoiceItem $item */
        foreach ($items as $item) {
        }
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_by_reference_value() {
        assert_rule(
            &AddForeachVarTagVariableName,
            r#"<?php
class InvoiceController
{
    public function show($items)
    {
        /** @var InvoiceItem */
        foreach ($items as &$item) {
        }
    }
}"#,
            r#"<?php
class InvoiceController
{
    public function show($items)
    {
        /** @var InvoiceItem */
        foreach ($items as &$item) {
        }
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_destructured_value() {
        assert_rule(
            &AddForeachVarTagVariableName,
            r#"<?php
class InvoiceController
{
    public function show($items)
    {
        /** @var InvoiceItem */
        foreach ($items as [$first, $second]) {
        }

        /** @var InvoiceItem */
        foreach ($items as list($first, $second)) {
        }
    }
}"#,
            r#"<?php
class InvoiceController
{
    public function show($items)
    {
        /** @var InvoiceItem */
        foreach ($items as [$first, $second]) {
        }

        /** @var InvoiceItem */
        foreach ($items as list($first, $second)) {
        }
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_docblock_separated_from_the_foreach_by_another_comment() {
        assert_rule(
            &AddForeachVarTagVariableName,
            r#"<?php
class InvoiceController
{
    public function show($items)
    {
        /** @var InvoiceItem */
        // walk the items
        foreach ($items as $item) {
        }
    }
}"#,
            r#"<?php
class InvoiceController
{
    public function show($items)
    {
        /** @var InvoiceItem */
        // walk the items
        foreach ($items as $item) {
        }
    }
}"#,
        );
    }

    #[test]
    fn leaves_the_var_tag_above_an_assignment() {
        assert_rule(
            &AddForeachVarTagVariableName,
            r#"<?php
class InvoiceController
{
    public function show($items)
    {
        /** @var InvoiceItem */
        $item = $items[0];
    }
}"#,
            r#"<?php
class InvoiceController
{
    public function show($items)
    {
        /** @var InvoiceItem */
        $item = $items[0];
    }
}"#,
        );
    }
}
