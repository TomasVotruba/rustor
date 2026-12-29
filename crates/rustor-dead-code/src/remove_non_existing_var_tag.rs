//! Drops an inline `@var` tag naming a variable its function never mentions,
//! a leftover from code that moved on. The scope must read no variable by a
//! runtime name. A nameless `@var` goes only above a `return;` or a
//! `return new Foo()` it cannot describe, and a `@var` right before a block's
//! closing brace goes too. A docblock sharing the statement with another
//! comment, a tag with a description, or a `$this` tag outside functions, is
//! kept. A tag whose type matches the variable assigned from a call below is
//! renamed to it instead.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Arena, Node};
use php_parser::token::{Token, TokenId};
use php_parser::visitor::leading::leading_token_mut;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::{self, doc_comment, remove_tag_lines};
use rustor_base::rule::internal::funccall::single_name_part;
use rustor_base::rule::internal::nodeutil::{identifier_name, node_id, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, leading_token, token_text};
use rustor_base::rule::internal::tokens;
use rustor_base::rule::internal::variablescope::count_variable;

/// Functions that read local variables by a runtime name. `extract()` and
/// `parse_str()` only write them, so they do not keep a tag.
const HIDDEN_READ_FUNCTIONS: &[&str] = &["compact", "get_defined_vars"];

/// Removes `@var` tags naming variables their scope never mentions.
#[derive(Default)]
pub struct RemoveNonExistingVarTag;

impl RemoveNonExistingVarTag {
    pub fn new() -> Self {
        RemoveNonExistingVarTag
    }
}

/// The edits one pass over the scopes decides.
#[derive(Default)]
struct Edits {
    /// Per statement, the doc comment index and its new text
    docblocks: HashMap<usize, (usize, String)>,
    /// The blocks whose closing brace may carry a dangling tag
    blocks: HashSet<usize>,
}

impl Rule for RemoveNonExistingVarTag {
    fn name(&self) -> &'static str {
        "remove-non-existing-var-tag"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["@var"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut edits = Edits::default();
        prune_scope(root, &mut edits);
        inspect(root, &mut |node| {
            if is_function_like(node) {
                prune_scope(node, &mut edits);
            }
            true
        });
        if edits.docblocks.is_empty() && edits.blocks.is_empty() {
            return false;
        }

        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let node_address = node_id(node);
            if let Some((doc_index, new_value)) = edits.docblocks.get(&node_address)
                && let Some(carrier) = leading_token_mut(node)
            {
                docblock::update(arena, carrier, *doc_index, new_value);
                changed = true;
            }
            if edits.blocks.contains(&node_address)
                && let Node::StmtStmtList(list) = node
                && let Some(closing) = &mut list.close_curly_bracket_tkn
            {
                changed |= prune_dangling_tags(arena, closing);
            }
            true
        });
        changed
    }
}

fn is_function_like(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::StmtFunction(_) | Node::StmtClassMethod(_) | Node::ExprClosure(_)
    )
}

/// Visits the statements of one scope, leaving nested functions and closures
/// to their own pass.
fn prune_scope(scope: &Node<'_>, edits: &mut Edits) {
    if has_hidden_read(scope) {
        return;
    }
    let start = node_id(scope);
    inspect(scope, &mut |node| {
        if node_id(node) != start && is_function_like(node) {
            return false;
        }
        match node {
            Node::StmtExpression(_)
            | Node::StmtReturn(_)
            | Node::StmtEcho(_)
            | Node::StmtIf(_)
            | Node::StmtWhile(_)
            | Node::StmtSwitch(_)
            | Node::StmtForeach(_)
            | Node::StmtStatic(_) => prune_statement(scope, node, edits),
            Node::StmtStmtList(_) => {
                edits.blocks.insert(node_id(node));
            }
            _ => {}
        }
        true
    });
}

/// Drops the `@var` tags of a docblock sitting right before a block's closing
/// brace: no statement follows for them to describe. An emptied docblock goes
/// with the indentation before it, keeping the lines around it. Returns whether it changed the brace.
fn prune_dangling_tags<'a>(arena: &'a Arena, closing: &mut &'a Token<'a>) -> bool {
    if comment_count(closing) != 1 {
        return false;
    }
    let Some((doc_index, comment)) = doc_comment(Some(closing)) else {
        return false;
    };
    let (new_value, changed) = remove_tag_lines(comment, |tag| {
        tag.name == "@var" && !tag.r#type.is_empty() && tag.description.is_empty()
    });
    if !changed {
        return false;
    }
    if !docblock::is_empty(&new_value) {
        docblock::update(arena, closing, doc_index, &new_value);
        return true;
    }

    let mut free_floating = closing.free_floating.unwrap_or_default().to_vec();
    if doc_index > 0 && free_floating[doc_index - 1].id == TokenId::T_WHITESPACE {
        let whitespace = free_floating[doc_index - 1].bytes();
        let keep = whitespace
            .iter()
            .rposition(|&byte| byte == b'\n')
            .map_or(0, |index| index + 1);
        let value: &'a [u8] = arena.alloc_slice_copy(&whitespace[..keep]);
        free_floating[doc_index - 1].value = Some(value);
    }
    free_floating.remove(doc_index);
    let trivia: tokens::Trivia<'a> = if free_floating.is_empty() {
        None
    } else {
        Some(arena.alloc_slice_copy(&free_floating))
    };
    *closing = tokens::with_trivia(arena, closing, trivia);
    true
}

/// Whether a subtree may read a local variable without naming it: a
/// variable-variable, `compact()`, `get_defined_vars()`, `eval` or an include.
fn has_hidden_read(scope: &Node<'_>) -> bool {
    let mut found = false;
    inspect(scope, &mut |node| {
        match node {
            Node::ExprVariable(variable) if !matches!(variable.name, Some(Node::Identifier(_))) => found = true,
            Node::ExprFunctionCall(call)
                if single_name_part(call.function.as_ref())
                    .is_some_and(|part| HIDDEN_READ_FUNCTIONS.contains(&text(part.value).to_lowercase().as_str())) =>
            {
                found = true
            }
            Node::ExprEval(_)
            | Node::ExprInclude(_)
            | Node::ExprIncludeOnce(_)
            | Node::ExprRequire(_)
            | Node::ExprRequireOnce(_) => found = true,
            _ => {}
        }
        !found
    });
    found
}

fn prune_statement(scope: &Node<'_>, statement: &Node<'_>, edits: &mut Edits) {
    let Some(carrier) = leading_token(statement) else {
        return;
    };
    if comment_count(carrier) != 1 {
        return;
    }
    let Some((doc_index, comment)) = doc_comment(Some(carrier)) else {
        return;
    };
    if let Some(new_value) = rename_tag(scope, statement, comment) {
        edits.docblocks.insert(node_id(statement), (doc_index, new_value));
        return;
    }
    let (new_value, changed) = remove_tag_lines(comment, |tag| {
        if tag.name != "@var" || tag.r#type.is_empty() || !tag.description.is_empty() {
            return false;
        }
        if tag.variable.is_empty() {
            return is_nameless_tag_dead(statement, &tag.r#type);
        }
        // the object rendering a view or template, known only to the IDE
        if tag.variable_name() == "$this" && !is_function_like(scope) {
            return false;
        }
        count_variable(scope, tag.variable_name()) == 0
    });
    if changed {
        edits.docblocks.insert(node_id(statement), (doc_index, new_value));
    }
}

/// Renames the only `@var` tag to the variable assigned below it, when the
/// scope never mentions the old name and the type fits the new one.
fn rename_tag(scope: &Node<'_>, statement: &Node<'_>, comment: &str) -> Option<String> {
    let assigned = variable_assigned_from_call(statement)?;
    if docblock::count_tags(comment, "@var") != 1 {
        return None;
    }

    let mut lines: Vec<String> = comment.split('\n').map(str::to_owned).collect();
    let (index, tag) = lines.iter().enumerate().find_map(|(index, line)| {
        docblock::parse_tag_line(line)
            .filter(|tag| tag.name == "@var")
            .map(|tag| (index, tag))
    })?;
    if tag.variable.is_empty()
        || !tag.description.is_empty()
        || !is_type_named_as(&tag.r#type, assigned)
        || count_variable(scope, tag.variable_name()) != 0
    {
        return None;
    }

    lines[index] = lines[index].replacen(tag.variable_name(), assigned, 1);
    Some(lines.join("\n"))
}

/// The variable of a `$variable = call();` statement, `$` included. Any other
/// value shows its type already.
fn variable_assigned_from_call<'a>(statement: &Node<'a>) -> Option<&'a str> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let Some(Node::ExprAssign(assign)) = &expression.expr else {
        return None;
    };
    if !matches!(
        assign.expr,
        Some(
            Node::ExprFunctionCall(_)
                | Node::ExprMethodCall(_)
                | Node::ExprNullsafeMethodCall(_)
                | Node::ExprStaticCall(_)
        )
    ) {
        return None;
    }
    let Some(Node::ExprVariable(variable)) = &assign.var else {
        return None;
    };
    identifier_name(variable.name.as_ref())
}

/// Whether the variable carries the short name of a single, maybe nullable,
/// type: `ProductInterface` fits `$product` and `$firstProduct`.
fn is_type_named_as(tag_type: &str, variable: &str) -> bool {
    let mut members = tag_type
        .trim_start_matches('?')
        .split('|')
        .filter(|member| !member.eq_ignore_ascii_case("null"));
    let (Some(member), None) = (members.next(), members.next()) else {
        return false;
    };
    let short_name = member.rsplit('\\').next().unwrap_or(member);
    let short_name = short_name.strip_suffix("Interface").unwrap_or(short_name);
    let variable = variable.trim_start_matches('$');

    !short_name.is_empty()
        && (variable.eq_ignore_ascii_case(short_name)
            || (short_name.starts_with(|letter: char| letter.is_ascii_uppercase()) && variable.ends_with(short_name)))
}

/// Whether a nameless `@var` sits above a return it cannot narrow: one with no
/// value, or a `new` of a class the tag does not name generically.
fn is_nameless_tag_dead(statement: &Node<'_>, tag_type: &str) -> bool {
    let Node::StmtReturn(return_statement) = statement else {
        return false;
    };
    let Some(expr) = &return_statement.expr else {
        return true;
    };
    let Node::ExprNew(new) = expr else {
        return false;
    };
    let Some(class @ (Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_))) = &new.class else {
        return false;
    };
    match tag_type.split_once('<') {
        None => true,
        Some((base, _)) => !base.eq_ignore_ascii_case(&token_text(class)),
    }
}

fn comment_count(carrier: &Token<'_>) -> usize {
    carrier
        .free_floating
        .unwrap_or_default()
        .iter()
        .filter(|floating| floating.id == TokenId::T_COMMENT || floating.id == TokenId::T_DOC_COMMENT)
        .count()
}

#[cfg(test)]
mod tests {
    use super::RemoveNonExistingVarTag;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveNonExistingVarTag::new(), source, expected);
    }

    #[test]
    fn removes_a_tag_naming_a_variable_the_method_never_mentions() {
        check(
            "<?php
class SomeClass
{
    public function get()
    {
        /** @var Training[] $trainings */
        return $this->getData();
    }
}",
            "<?php
class SomeClass
{
    public function get()
    {
        return $this->getData();
    }
}",
        );
    }

    #[test]
    fn renames_a_tag_whose_type_matches_the_variable_assigned_from_a_call() {
        check(
            "<?php
function first($storage)
{
    /** @var ProductVariantInterface $product */
    $productVariant = $storage->get('variant');

    /**
     * @var \\App\\Entity\\Order|null $entity
     */
    $firstOrder = find();
}",
            "<?php
function first($storage)
{
    /** @var ProductVariantInterface $productVariant */
    $productVariant = $storage->get('variant');

    /**
     * @var \\App\\Entity\\Order|null $firstOrder
     */
    $firstOrder = find();
}",
        );
    }

    #[test]
    fn removes_a_tag_whose_type_does_not_match_the_assigned_variable() {
        check(
            "<?php
function first($user, $page)
{
    /** @var CustomerInterface $customer */
    $email = $user->getCustomer()->getEmail();

    /** @var NodeElement $variantRow */
    $variantRows = $page->findAll();

    /** @var Order $entity */
    $border = $page->getBorder();

    /** @var Product $entity */
    $product = null;
}",
            "<?php
function first($user, $page)
{
    $email = $user->getCustomer()->getEmail();

    $variantRows = $page->findAll();

    $border = $page->getBorder();

    $product = null;
}",
        );
    }

    #[test]
    fn keeps_a_tag_naming_a_variable_used_elsewhere_in_the_scope() {
        check(
            "<?php
function run($constructorMethod)
{
    /** @var ClassMethod $constructorMethod */
    if ($constructorMethod !== null) {
    }

    /** @var ClassMethod $notHere */
    if ($constructorMethod !== null) {
    }
}",
            "<?php
function run($constructorMethod)
{
    /** @var ClassMethod $constructorMethod */
    if ($constructorMethod !== null) {
    }

    if ($constructorMethod !== null) {
    }
}",
        );
    }

    #[test]
    fn removes_nameless_tags_above_a_bare_return_or_a_new() {
        check(
            "<?php
function first()
{
    /** @var int */
    return;
}

function second()
{
    /** @var array<string, string> */
    return new stdClass;
}",
            "<?php
function first()
{
    return;
}

function second()
{
    return new stdClass;
}",
        );
    }

    #[test]
    fn removes_a_tag_in_a_scope_that_only_writes_variables_by_a_runtime_name() {
        check(
            "<?php
function first(array $options)
{
    extract($options);
    /** @var string $a */
    $callback = 1;
}",
            "<?php
function first(array $options)
{
    extract($options);
    $callback = 1;
}",
        );
    }

    #[test]
    fn removes_a_dangling_tag_before_a_closing_brace_keeping_the_lines_around_it() {
        check(
            "<?php
function first($value)
{
    while ($value = false) {
        /** @var array $value */

    }
}",
            "<?php
function first($value)
{
    while ($value = false) {


    }
}",
        );
    }

    #[test]
    fn keeps_a_this_tag_of_a_view() {
        let source = "<?php

/**
 * @var \\App\\View $this
 * @var Post[] $posts
 */
foreach ($posts as $post) {
    echo $post;
}";
        check(source, source);

        let reversed = "<?php

/**
 * @var $this View
 * @var $model SettingsForm
 */

register($model);
";
        check(reversed, reversed);
    }

    #[test]
    fn keeps_a_dangling_docblock_holding_another_tag_or_a_described_tag() {
        let source = "<?php
function first($value)
{
    if ($value) {
        /** @todo later */
    }
    if ($value) {
        /** @var array $value the value */
    }
}";
        check(source, source);
    }

    #[test]
    fn keeps_tags_in_a_scope_with_hidden_reads_next_to_another_comment_or_narrowing_a_value() {
        let source = "<?php
function first(array $options)
{
    $all = compact('a');
    /** @var string $a */
    $callback = 1;
}

function second()
{
    /** @var \\stdClass $nonExisting */
    // Load data
    $return[] = load();
}

function third()
{
    /** @var int|false|null */
    return filter_input(INPUT_GET, 'value', FILTER_VALIDATE_INT);
}

function fourth()
{
    /** @var self<TValue, never> */
    return new self();
}";
        check(source, source);
    }
}
