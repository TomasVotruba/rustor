//! Completes a `@var` docblock that states a type but no variable with the
//! name the following assignment writes to, so `/** @var Invoice */` above
//! `$invoice = ...` becomes `/** @var Invoice $invoice */`. A nameless
//! `@param` is filled the same way from a method's sole untyped parameter.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::nodewalk;
use rustor_base::rule::internal::tokens;

/// Names the nameless `@var` and `@param` tags.
pub struct AddVarParamTagVariableName;

impl Rule for AddVarParamTagVariableName {
    fn name(&self) -> &'static str {
        "add-var-param-tag-variable-name"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            match node {
                Node::ExprAssign(assign) => {
                    let assigns_array_literal = matches!(assign.expr, Some(Node::ExprArray(_)));
                    let Some(Node::ExprVariable(variable)) = &mut assign.var else {
                        return true;
                    };
                    // a variable-variable has no token to read the spelling from
                    let Some(Node::Identifier(identifier)) = &mut variable.name else {
                        return true;
                    };
                    let Some(carrier) = identifier.identifier_tkn.as_mut() else {
                        return true;
                    };
                    let Some((doc_index, comment)) = docblock::doc_comment(Some(*carrier)) else {
                        return true;
                    };
                    let name = String::from_utf8_lossy(identifier.value.unwrap_or_default()).into_owned();
                    if let Some(new_value) = add_variable_name(comment, &name, assigns_array_literal) {
                        changed = true;
                        set_comment(arena, carrier, doc_index, &new_value);
                    }
                }
                Node::StmtClassMethod(method) => {
                    let Some(name) = sole_untyped_parameter_name(method.params.as_deref()) else {
                        return true;
                    };
                    let Some(carrier) = docblock::leading_token_mut(method) else {
                        return true;
                    };
                    let Some((doc_index, comment)) = docblock::doc_comment(Some(*carrier)) else {
                        return true;
                    };
                    if let Some(new_value) = add_param_variable_name(comment, &name) {
                        changed = true;
                        set_comment(arena, carrier, doc_index, &new_value);
                    }
                }
                _ => {}
            }
            true
        });
        changed
    }
}

fn set_comment<'a>(
    arena: &'a php_parser::ast::Arena,
    carrier: &mut &'a php_parser::token::Token<'a>,
    doc_index: usize,
    value: &str,
) {
    let mut trivia = carrier.free_floating.unwrap_or_default().to_vec();
    let Some(comment) = trivia.get_mut(doc_index) else {
        return;
    };
    let text: &'a str = arena.alloc_str(value);
    comment.value = Some(text.as_bytes());
    let trivia: &'a [php_parser::token::Token<'a>] = arena.alloc_slice_copy(&trivia);
    *carrier = tokens::with_trivia(arena, carrier, Some(trivia));
}

/// The name of a method's only parameter, with its leading `$`, when it
/// declares no native type.
fn sole_untyped_parameter_name(parameters: Option<&[Node<'_>]>) -> Option<String> {
    let [Node::Parameter(parameter)] = parameters? else {
        return None;
    };
    if parameter.r#type.is_some() {
        return None;
    }
    let Some(Node::ExprVariable(variable)) = &parameter.var else {
        return None;
    };
    let Some(Node::Identifier(identifier)) = &variable.name else {
        return None;
    };
    Some(String::from_utf8_lossy(identifier.value.unwrap_or_default()).into_owned())
}

/// The docblock with the variable appended to its single nameless `@param`.
fn add_param_variable_name(comment: &str, variable_name: &str) -> Option<String> {
    if count_tag(comment, "@param") != 1 {
        return None;
    }
    let mut changed = false;
    let lines: Vec<String> = comment
        .split('\n')
        .map(|line| match nameless_tag_line(line, "@param") {
            Some((head, type_text, tail)) if brackets_close(type_text) => {
                changed = true;
                format!("{head}{type_text} {variable_name}{tail}")
            }
            _ => line.to_string(),
        })
        .collect();
    changed.then(|| lines.join("\n"))
}

/// The docblock with the variable appended to its single nameless `@var`. An
/// array literal assignment leaves a tag typing something else untouched.
fn add_variable_name(comment: &str, variable_name: &str, assigns_array_literal: bool) -> Option<String> {
    if count_tag(comment, "@var") != 1 {
        return None;
    }
    let mut changed = false;
    let lines: Vec<String> = comment
        .split('\n')
        .map(|line| match nameless_tag_line(line, "@var") {
            Some((head, type_text, tail))
                if brackets_close(type_text) && (!assigns_array_literal || holds_array_type(type_text)) =>
            {
                changed = true;
                format!("{head}{type_text} {variable_name}{tail}")
            }
            _ => line.to_string(),
        })
        .collect();
    changed.then(|| lines.join("\n"))
}

/// Counts the tag occurrences ending at a word boundary, up to two.
fn count_tag(comment: &str, tag: &str) -> usize {
    let mut count = 0;
    let mut start = 0;
    while let Some(offset) = comment[start..].find(tag) {
        let end = start + offset + tag.len();
        if !comment.as_bytes().get(end).is_some_and(|&byte| is_word(byte)) {
            count += 1;
            if count == 2 {
                break;
            }
        }
        start = end;
    }
    count
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | b'\x0C')
}

/// Splits a tag line ending right after its type, as
/// `^(\s*(?:/\*\*|\*)?\s*@tag\s+)([^\s$]\S*?)(\s*(?:\*/)?\s*)$` does, into the
/// text ahead of the type, the type and the trailing scaffolding.
fn nameless_tag_line<'l>(line: &'l str, tag: &str) -> Option<(&'l str, &'l str, &'l str)> {
    let bytes = line.as_bytes();
    let skip_space = |mut index: usize| {
        while index < bytes.len() && is_space(bytes[index]) {
            index += 1;
        }
        index
    };
    let mut index = skip_space(0);
    if line[index..].starts_with("/**") {
        index += 3;
    } else if line[index..].starts_with('*') {
        index += 1;
    }
    index = skip_space(index);
    if !line[index..].starts_with(tag) {
        return None;
    }
    index += tag.len();
    if index >= bytes.len() || !is_space(bytes[index]) {
        return None;
    }
    let type_start = skip_space(index);
    if type_start >= bytes.len() || bytes[type_start] == b'$' {
        return None;
    }
    let mut type_end = type_start;
    while type_end < bytes.len() && !is_space(bytes[type_end]) {
        type_end += 1;
    }
    let rest = &line[type_end..];
    let word = &line[type_start..type_end];
    // the type is lazy, so a closer glued to it stays out of it
    if word.len() > 2 && word.ends_with("*/") && rest.bytes().all(is_space) {
        return Some((&line[..type_start], &word[..word.len() - 2], &line[type_end - 2..]));
    }
    let trimmed = rest.trim_start_matches(|character: char| character.is_ascii() && is_space(character as u8));
    let trimmed = trimmed.strip_prefix("*/").unwrap_or(trimmed);
    if !trimmed.bytes().all(is_space) {
        return None;
    }
    Some((&line[..type_start], word, rest))
}

/// Whether every bracket the type opens is closed again within it.
fn brackets_close(type_text: &str) -> bool {
    let mut open = Vec::new();
    for character in type_text.chars() {
        match character {
            '{' | '<' | '(' | '[' => open.push(character),
            '}' | '>' | ')' | ']' if open.pop().map(closer_for) != Some(character) => return false,
            _ => {}
        }
    }
    open.is_empty()
}

fn closer_for(opener: char) -> char {
    match opener {
        '{' => '}',
        '<' => '>',
        '(' => ')',
        _ => ']',
    }
}

/// Whether a type can describe an array literal through any union member.
fn holds_array_type(type_text: &str) -> bool {
    type_text
        .strip_prefix('?')
        .unwrap_or(type_text)
        .split('|')
        .any(is_array_type)
}

/// Whether a single union member describes an array; `mixed` counts.
fn is_array_type(member: &str) -> bool {
    let lowered = member.strip_prefix('\\').unwrap_or(member).to_lowercase();
    if lowered.ends_with("[]") {
        return true;
    }
    [
        "array",
        "iterable",
        "list",
        "mixed",
        "non-empty-array",
        "non-empty-list",
    ]
    .iter()
    .any(|array_type| {
        lowered == *array_type
            || lowered.starts_with(&format!("{array_type}<"))
            || lowered.starts_with(&format!("{array_type}{{"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn names_a_one_line_var_tag_from_the_assigned_variable() {
        assert_rule(
            &AddVarParamTagVariableName,
            r#"<?php
class Controller
{
    public function create($data)
    {
        /** @var Invoice */
        $myinvoice = $this->get('invoice_service')->createInvoice($data);
    }
}"#,
            r#"<?php
class Controller
{
    public function create($data)
    {
        /** @var Invoice $myinvoice */
        $myinvoice = $this->get('invoice_service')->createInvoice($data);
    }
}"#,
        );
    }

    #[test]
    fn names_a_var_tag_spread_over_several_lines() {
        assert_rule(
            &AddVarParamTagVariableName,
            r#"<?php
class Controller
{
    public function create($data)
    {
        /**
         * @var Invoice
         */
        $invoice = $this->createInvoice($data);
    }
}"#,
            r#"<?php
class Controller
{
    public function create($data)
    {
        /**
         * @var Invoice $invoice
         */
        $invoice = $this->createInvoice($data);
    }
}"#,
        );
    }

    #[test]
    fn keeps_the_tags_surrounding_the_var_tag() {
        assert_rule(
            &AddVarParamTagVariableName,
            r#"<?php
class Controller
{
    public function create($data)
    {
        /**
         * The created invoice.
         *
         * @var Invoice
         * @see InvoiceFactory
         */
        $invoice = $this->createInvoice($data);
    }
}"#,
            r#"<?php
class Controller
{
    public function create($data)
    {
        /**
         * The created invoice.
         *
         * @var Invoice $invoice
         * @see InvoiceFactory
         */
        $invoice = $this->createInvoice($data);
    }
}"#,
        );
    }

    #[test]
    fn names_a_union_type() {
        assert_rule(
            &AddVarParamTagVariableName,
            r#"<?php
class Controller
{
    public function create($data)
    {
        /** @var Invoice|null */
        $invoice = $this->createInvoice($data);
    }
}"#,
            r#"<?php
class Controller
{
    public function create($data)
    {
        /** @var Invoice|null $invoice */
        $invoice = $this->createInvoice($data);
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_var_tag_whose_type_an_array_literal_cannot_hold() {
        assert_rule(
            &AddVarParamTagVariableName,
            r#"<?php
class Controller
{
    public function create()
    {
        /** @var Customer */
        $customers = [];
    }
}"#,
            r#"<?php
class Controller
{
    public function create()
    {
        /** @var Customer */
        $customers = [];
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_var_tag_typing_a_long_array_literal_as_a_single_object() {
        assert_rule(
            &AddVarParamTagVariableName,
            r#"<?php
class Controller
{
    public function create()
    {
        /** @var Customer */
        $customers = array();
    }
}"#,
            r#"<?php
class Controller
{
    public function create()
    {
        /** @var Customer */
        $customers = array();
    }
}"#,
        );
    }

    #[test]
    fn names_an_array_literal_when_the_tag_types_an_array() {
        assert_rule(
            &AddVarParamTagVariableName,
            r#"<?php
class Controller
{
    public function create()
    {
        /** @var Customer[] */
        $customers = [];

        /** @var array<int,Customer> */
        $indexed = [];

        /** @var iterable */
        $walked = [];

        /** @var mixed */
        $anything = [];
    }
}"#,
            r#"<?php
class Controller
{
    public function create()
    {
        /** @var Customer[] $customers */
        $customers = [];

        /** @var array<int,Customer> $indexed */
        $indexed = [];

        /** @var iterable $walked */
        $walked = [];

        /** @var mixed $anything */
        $anything = [];
    }
}"#,
        );
    }

    #[test]
    fn names_an_array_literal_when_one_union_member_is_an_array() {
        assert_rule(
            &AddVarParamTagVariableName,
            r#"<?php
class Controller
{
    public function create()
    {
        /** @var Customer[]|null */
        $customers = [];
    }
}"#,
            r#"<?php
class Controller
{
    public function create()
    {
        /** @var Customer[]|null $customers */
        $customers = [];
    }
}"#,
        );
    }

    #[test]
    fn leaves_an_array_literal_typed_as_a_nullable_object() {
        assert_rule(
            &AddVarParamTagVariableName,
            r#"<?php
class Controller
{
    public function create()
    {
        /** @var ?Customer */
        $customers = [];
    }
}"#,
            r#"<?php
class Controller
{
    public function create()
    {
        /** @var ?Customer */
        $customers = [];
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_var_tag_that_already_names_its_variable() {
        assert_rule(
            &AddVarParamTagVariableName,
            r#"<?php
class Controller
{
    public function create($data)
    {
        /** @var Invoice $invoice */
        $invoice = $this->createInvoice($data);
    }
}"#,
            r#"<?php
class Controller
{
    public function create($data)
    {
        /** @var Invoice $invoice */
        $invoice = $this->createInvoice($data);
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_var_tag_that_trails_a_description() {
        assert_rule(
            &AddVarParamTagVariableName,
            r#"<?php
class Controller
{
    public function create($data)
    {
        /** @var Invoice the created invoice */
        $invoice = $this->createInvoice($data);
    }
}"#,
            r#"<?php
class Controller
{
    public function create($data)
    {
        /** @var Invoice the created invoice */
        $invoice = $this->createInvoice($data);
    }
}"#,
        );
    }

    #[test]
    fn leaves_an_array_shape_spread_over_several_lines() {
        assert_rule(
            &AddVarParamTagVariableName,
            r#"<?php
class Controller
{
    public function create($json)
    {
        /** @var array{
         *     categories?: array<string, array{label: string}>,
         *     messages?: array<int, string>,
         * } */
        $data = json_decode($json, true);
    }
}"#,
            r#"<?php
class Controller
{
    public function create($json)
    {
        /** @var array{
         *     categories?: array<string, array{label: string}>,
         *     messages?: array<int, string>,
         * } */
        $data = json_decode($json, true);
    }
}"#,
        );
    }

    #[test]
    fn names_an_array_shape_that_closes_on_its_own_line() {
        assert_rule(
            &AddVarParamTagVariableName,
            r#"<?php
class Controller
{
    public function create($json)
    {
        /** @var array{id:int} */
        $data = json_decode($json, true);
    }
}"#,
            r#"<?php
class Controller
{
    public function create($json)
    {
        /** @var array{id:int} $data */
        $data = json_decode($json, true);
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_docblock_carrying_more_than_one_var_tag() {
        assert_rule(
            &AddVarParamTagVariableName,
            r#"<?php
class Controller
{
    public function create($data)
    {
        /**
         * @var Invoice
         * @var Receipt
         */
        $invoice = $this->createInvoice($data);
    }
}"#,
            r#"<?php
class Controller
{
    public function create($data)
    {
        /**
         * @var Invoice
         * @var Receipt
         */
        $invoice = $this->createInvoice($data);
    }
}"#,
        );
    }

    #[test]
    fn leaves_an_assignment_that_does_not_write_to_a_plain_variable() {
        assert_rule(
            &AddVarParamTagVariableName,
            r#"<?php
class Controller
{
    public function create($data)
    {
        /** @var Invoice */
        $this->invoice = $this->createInvoice($data);
    }
}"#,
            r#"<?php
class Controller
{
    public function create($data)
    {
        /** @var Invoice */
        $this->invoice = $this->createInvoice($data);
    }
}"#,
        );
    }

    #[test]
    fn leaves_an_assignment_without_a_docblock() {
        assert_rule(
            &AddVarParamTagVariableName,
            r#"<?php
class Controller
{
    public function create($data)
    {
        $invoice = $this->createInvoice($data);
    }
}"#,
            r#"<?php
class Controller
{
    public function create($data)
    {
        $invoice = $this->createInvoice($data);
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_line_comment_alone() {
        assert_rule(
            &AddVarParamTagVariableName,
            r#"<?php
class Controller
{
    public function create($data)
    {
        // @var Invoice
        $invoice = $this->createInvoice($data);
    }
}"#,
            r#"<?php
class Controller
{
    public function create($data)
    {
        // @var Invoice
        $invoice = $this->createInvoice($data);
    }
}"#,
        );
    }

    #[test]
    fn names_a_nameless_param_tag_from_the_sole_parameter() {
        assert_rule(
            &AddVarParamTagVariableName,
            r#"<?php
class AccountingFactory
{
    /**
     * @param array
     * @return AccountingEntry
     */
    private function createAccountingEntryForPaymentData($data)
    {
    }
}"#,
            r#"<?php
class AccountingFactory
{
    /**
     * @param array $data
     * @return AccountingEntry
     */
    private function createAccountingEntryForPaymentData($data)
    {
    }
}"#,
        );
    }

    #[test]
    fn names_a_one_line_param_tag_from_the_sole_parameter() {
        assert_rule(
            &AddVarParamTagVariableName,
            r#"<?php
class AccountingFactory
{
    /** @param array */
    private function process($data)
    {
    }
}"#,
            r#"<?php
class AccountingFactory
{
    /** @param array $data */
    private function process($data)
    {
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_nameless_param_tag_when_the_parameter_is_natively_typed() {
        assert_rule(
            &AddVarParamTagVariableName,
            r#"<?php
class AccountingFactory
{
    /**
     * @param array
     */
    private function process(array $data)
    {
    }
}"#,
            r#"<?php
class AccountingFactory
{
    /**
     * @param array
     */
    private function process(array $data)
    {
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_nameless_param_tag_when_the_method_takes_several_parameters() {
        assert_rule(
            &AddVarParamTagVariableName,
            r#"<?php
class AccountingFactory
{
    /**
     * @param array
     */
    private function process($data, $flag)
    {
    }
}"#,
            r#"<?php
class AccountingFactory
{
    /**
     * @param array
     */
    private function process($data, $flag)
    {
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_docblock_carrying_more_than_one_param_tag() {
        assert_rule(
            &AddVarParamTagVariableName,
            r#"<?php
class AccountingFactory
{
    /**
     * @param array
     * @param int
     */
    private function process($data)
    {
    }
}"#,
            r#"<?php
class AccountingFactory
{
    /**
     * @param array
     * @param int
     */
    private function process($data)
    {
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_param_tag_that_already_names_its_variable() {
        assert_rule(
            &AddVarParamTagVariableName,
            r#"<?php
class AccountingFactory
{
    /**
     * @param array $data
     */
    private function process($data)
    {
    }
}"#,
            r#"<?php
class AccountingFactory
{
    /**
     * @param array $data
     */
    private function process($data)
    {
    }
}"#,
        );
    }
}
