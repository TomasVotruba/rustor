//! Drops a method's docblock tags that contradict its native signature: a
//! `@param` naming a variable no parameter declares, and an `@return` whose
//! scalar type is mutually exclusive with the native return type. A lone
//! mismatching `@param` over a lone parameter is left to correct-param-tag-name,
//! and a near-match typo of a real parameter is kept.

use std::collections::HashSet;

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::nearmatch::is_near_match;
use rustor_base::rule::internal::nodewalk;

/// Native return keywords sharing no subtype relation with one another.
const EXCLUSIVE_SCALARS: &[&str] = &["string", "int", "float", "bool", "array"];

/// Strips stale `@param` and contradicting `@return` tags.
pub struct RemoveMismatchingTags;

impl Rule for RemoveMismatchingTags {
    fn name(&self) -> &'static str {
        "remove-mismatching-tags"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut rewritten = false;
        nodewalk::inspect_mut(root, &mut |node| {
            let Node::StmtClassMethod(method) = node else {
                return true;
            };
            let parameter_names = declared_parameter_names(method.params.as_deref().unwrap_or_default());
            let declared_scalar = method
                .return_type
                .as_ref()
                .map(|return_type| scalar_base(&docblock::type_to_string(return_type)));
            let Some(carrier) = docblock::leading_token_mut(method) else {
                return true;
            };
            let Some((doc_index, comment)) = docblock::doc_comment(Some(*carrier)) else {
                return true;
            };

            let mut value = comment.to_string();
            let mut changed = false;

            // a lone parameter with a lone mismatching `@param` is left for
            // correct-param-tag-name to rename rather than dropped here
            if !correctable_sole_param(&value, &parameter_names)
                && let Some(pruned) = prune_mismatching_param_lines(&value, &parameter_names)
            {
                value = pruned;
                changed = true;
            }

            if let Some(declared_scalar) = declared_scalar.flatten()
                && let Some(pruned) = prune_return_lines(&value, declared_scalar)
            {
                value = pruned;
                changed = true;
            }

            if changed {
                docblock::update(arena, carrier, doc_index, &docblock::tidy(&value));
                rewritten = true;
            }
            true
        });
        rewritten
    }
}

/// Whether a method with exactly one parameter carries exactly one `@param`
/// tag naming no parameter, the shape correct-param-tag-name renames.
fn correctable_sole_param(comment: &str, parameter_names: &HashSet<String>) -> bool {
    if parameter_names.len() != 1 {
        return false;
    }
    let param_tags = docblock::parse(comment).params;
    let [param_tag] = param_tags.as_slice() else {
        return false;
    };
    !parameter_names.contains(&param_tag.name)
}

/// The method's parameter names, each with its leading `$`.
fn declared_parameter_names(parameters: &[Node<'_>]) -> HashSet<String> {
    parameters
        .iter()
        .filter_map(|parameter| {
            let Node::Parameter(parameter) = parameter else {
                return None;
            };
            let Some(Node::ExprVariable(variable)) = &parameter.var else {
                return None;
            };
            let Some(Node::Identifier(identifier)) = &variable.name else {
                return None;
            };
            Some(String::from_utf8_lossy(identifier.value.unwrap_or_default()).into_owned())
        })
        .collect()
}

/// The docblock without each `@param` block - the tag line plus the
/// continuation lines folded beneath it - whose variable names no parameter,
/// or none when no block was dropped.
fn prune_mismatching_param_lines(comment: &str, parameter_names: &HashSet<String>) -> Option<String> {
    let lines: Vec<&str> = comment.split('\n').collect();
    let mut kept = Vec::with_capacity(lines.len());
    let mut changed = false;

    let mut index = 0;
    while index < lines.len() {
        if strip_line_scaffolding(lines[index]).split_whitespace().next() != Some("@param") {
            kept.push(lines[index]);
            index += 1;
            continue;
        }
        let mut end = index + 1;
        while end < lines.len() && is_continuation_line(lines[end]) {
            end += 1;
        }
        let block_lines = &lines[index..end];
        match param_variable(block_lines) {
            Some(name) if !parameter_names.contains(name) && !nearly_declared(name, parameter_names) => {
                changed = true;
            }
            _ => kept.extend_from_slice(block_lines),
        }
        index = end;
    }
    changed.then(|| kept.join("\n"))
}

/// Whether a docblock line carries body text that is neither blank nor the
/// opening of another tag.
fn is_continuation_line(line: &str) -> bool {
    let text = strip_line_scaffolding(line);
    !text.is_empty() && !text.starts_with('@')
}

/// The first `$`-prefixed word across a `@param` block's lines.
fn param_variable<'l>(block_lines: &[&'l str]) -> Option<&'l str> {
    block_lines.iter().find_map(|line| {
        strip_line_scaffolding(line)
            .split_whitespace()
            .find(|field| field.starts_with('$'))
    })
}

/// Whether a `@param` variable is a near-match typo of a real parameter.
fn nearly_declared(name: &str, parameter_names: &HashSet<String>) -> bool {
    parameter_names.iter().any(|declared| is_near_match(name, declared))
}

/// One docblock line reduced to its text, without the comment delimiters and
/// the leading `*`.
fn strip_line_scaffolding(line: &str) -> &str {
    let trimmed = line.trim();
    let trimmed = trimmed.strip_prefix("/**").unwrap_or(trimmed);
    let trimmed = trimmed.strip_prefix("/*").unwrap_or(trimmed);
    let trimmed = trimmed.strip_suffix("*/").unwrap_or(trimmed);
    let trimmed = trimmed.strip_prefix('*').unwrap_or(trimmed);
    trimmed.trim()
}

/// The docblock without its `@return` line when that names a scalar other than
/// the declared one and carries no description, or none.
fn prune_return_lines(comment: &str, declared_scalar: &str) -> Option<String> {
    let return_tag = docblock::parse(comment).return_tag?;
    if !return_tag.description.is_empty() {
        return None;
    }
    let tagged_scalar = scalar_base(&return_tag.r#type)?;
    if tagged_scalar == declared_scalar {
        return None;
    }

    let mut kept = Vec::new();
    let mut removed = false;
    for line in comment.split('\n') {
        if !removed && docblock::parse_return_line(line).is_some() {
            removed = true;
            continue;
        }
        kept.push(line);
    }
    removed.then(|| kept.join("\n"))
}

/// The single exclusive-scalar keyword a type spells, ignoring a leading `?`.
fn scalar_base(type_text: &str) -> Option<&'static str> {
    let joined: String = type_text.split_whitespace().collect();
    let base = joined.strip_prefix('?').unwrap_or(&joined).to_lowercase();
    EXCLUSIVE_SCALARS.iter().copied().find(|scalar| *scalar == base)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn removes_param_tags_that_name_no_parameter_keeping_the_return_tag() {
        assert_rule(
            &RemoveMismatchingTags,
            r#"<?php
class Service
{
    /**
     * @param ScopingService $scopingService
     * @param int $roomres_id
     *
     * @return array
     */
    public function setInformationFromRoomReservation(RoomReservation $room_reservation): array
    {
    }
}"#,
            r#"<?php
class Service
{
    /**
     * @return array
     */
    public function setInformationFromRoomReservation(RoomReservation $room_reservation): array
    {
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_param_tag_that_names_a_real_parameter() {
        assert_rule(
            &RemoveMismatchingTags,
            r#"<?php
class Handler
{
    /**
     * @param Request $request
     */
    private function handle(Request $request)
    {
    }
}"#,
            r#"<?php
class Handler
{
    /**
     * @param Request $request
     */
    private function handle(Request $request)
    {
    }
}"#,
        );
    }

    #[test]
    fn drops_the_whole_docblock_when_only_mismatching_param_tags_remain() {
        assert_rule(
            &RemoveMismatchingTags,
            r#"<?php
class Handler
{
    /**
     * @param int $old
     * @param string $gone
     */
    private function handle($request)
    {
    }
}"#,
            r#"<?php
class Handler
{
    private function handle($request)
    {
    }
}"#,
        );
    }

    #[test]
    fn drops_the_continuation_rows_of_a_mismatching_multi_line_tag() {
        assert_rule(
            &RemoveMismatchingTags,
            r#"<?php
class Service
{
    /**
     * @param array{a: int, b: string,
     *              c: float} $legacy
     * @return bool
     */
    private function run($current)
    {
    }
}"#,
            r#"<?php
class Service
{
    /**
     * @return bool
     */
    private function run($current)
    {
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_matching_tag_next_to_a_mismatching_one() {
        assert_rule(
            &RemoveMismatchingTags,
            r#"<?php
class Handler
{
    /**
     * @param Request $request
     * @param int $stale
     */
    private function handle(Request $request)
    {
    }
}"#,
            r#"<?php
class Handler
{
    /**
     * @param Request $request
     */
    private function handle(Request $request)
    {
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_docblock_without_param_tags_untouched() {
        assert_rule(
            &RemoveMismatchingTags,
            r#"<?php
class Handler
{
    /**
     * Handle the request.
     */
    private function handle($request)
    {
    }
}"#,
            r#"<?php
class Handler
{
    /**
     * Handle the request.
     */
    private function handle($request)
    {
    }
}"#,
        );
    }

    #[test]
    fn matches_a_promoted_constructor_parameter() {
        assert_rule(
            &RemoveMismatchingTags,
            r#"<?php
class Service
{
    /**
     * @param LoggerInterface $logger
     * @param CacheInterface $cache
     */
    public function __construct(private LoggerInterface $logger)
    {
    }
}"#,
            r#"<?php
class Service
{
    /**
     * @param LoggerInterface $logger
     */
    public function __construct(private LoggerInterface $logger)
    {
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_lone_mismatching_param_for_correct_param_tag_name_to_rename() {
        assert_rule(
            &RemoveMismatchingTags,
            r#"<?php
class Service
{
    /**
     * @param bool $stale
     */
    private function set($flag)
    {
    }
}"#,
            r#"<?php
class Service
{
    /**
     * @param bool $stale
     */
    private function set($flag)
    {
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_param_whose_variable_is_a_plural_of_a_real_parameter() {
        assert_rule(
            &RemoveMismatchingTags,
            r#"<?php
class Pricing
{
    /**
     * @param array $optional_parameter
     *                  'pax'
     *                  'room_category'
     *                  'rate'
     * @return array
     */
    public function getPrices(\DateTime $starts_at, $optional_parameters = [])
    {
    }
}"#,
            r#"<?php
class Pricing
{
    /**
     * @param array $optional_parameter
     *                  'pax'
     *                  'room_category'
     *                  'rate'
     * @return array
     */
    public function getPrices(\DateTime $starts_at, $optional_parameters = [])
    {
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_param_whose_variable_trails_a_stray_comma_over_a_real_parameter() {
        assert_rule(
            &RemoveMismatchingTags,
            r#"<?php
class Contacts
{
    /**
     * @param integer $mainid, checkid
     *        boolean $person: true -> person, false -> company
     */
    public function mergeContacts($mainid, $checkids, $person): bool
    {
    }
}"#,
            r#"<?php
class Contacts
{
    /**
     * @param integer $mainid, checkid
     *        boolean $person: true -> person, false -> company
     */
    public function mergeContacts($mainid, $checkids, $person): bool
    {
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_param_whose_variable_differs_from_a_real_parameter_only_in_case() {
        assert_rule(
            &RemoveMismatchingTags,
            r#"<?php
class Availability
{
    /**
     * @param ScopingService $scopingservice
     */
    public function getRateAndAvailabilities($start_date, $credentials, $scopingService = null)
    {
    }
}"#,
            r#"<?php
class Availability
{
    /**
     * @param ScopingService $scopingservice
     */
    public function getRateAndAvailabilities($start_date, $credentials, $scopingService = null)
    {
    }
}"#,
        );
    }

    #[test]
    fn removes_a_return_tag_whose_scalar_contradicts_the_declared_array() {
        assert_rule(
            &RemoveMismatchingTags,
            r#"<?php
class ReportBuilder
{
    /**
     * @return string
     */
    private function getSalesReportData($start, $end): array
    {
    }
}"#,
            r#"<?php
class ReportBuilder
{
    private function getSalesReportData($start, $end): array
    {
    }
}"#,
        );
    }

    #[test]
    fn removes_an_int_tag_over_a_declared_string() {
        assert_rule(
            &RemoveMismatchingTags,
            r#"<?php
class Formatter
{
    /**
     * @return int
     */
    private function label(): string
    {
    }
}"#,
            r#"<?php
class Formatter
{
    private function label(): string
    {
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_return_tag_that_matches_the_declared_type() {
        assert_rule(
            &RemoveMismatchingTags,
            r#"<?php
class Repository
{
    /**
     * @return array
     */
    private function all(): array
    {
    }
}"#,
            r#"<?php
class Repository
{
    /**
     * @return array
     */
    private function all(): array
    {
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_generic_array_that_narrows_the_declared_array() {
        assert_rule(
            &RemoveMismatchingTags,
            r#"<?php
class Repository
{
    /**
     * @return array<string, int>
     */
    private function counts(): array
    {
    }
}"#,
            r#"<?php
class Repository
{
    /**
     * @return array<string, int>
     */
    private function counts(): array
    {
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_class_name_that_may_be_a_covariant_subtype() {
        assert_rule(
            &RemoveMismatchingTags,
            r#"<?php
class Repository
{
    /**
     * @return Contact
     */
    private function find(): Model
    {
    }
}"#,
            r#"<?php
class Repository
{
    /**
     * @return Contact
     */
    private function find(): Model
    {
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_mismatching_return_tag_that_carries_a_description() {
        assert_rule(
            &RemoveMismatchingTags,
            r#"<?php
class Repository
{
    /**
     * @return string the joined rows
     */
    private function rows(): array
    {
    }
}"#,
            r#"<?php
class Repository
{
    /**
     * @return string the joined rows
     */
    private function rows(): array
    {
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_nullable_scalar_whose_base_matches_the_declared_type() {
        assert_rule(
            &RemoveMismatchingTags,
            r#"<?php
class Repository
{
    /**
     * @return string
     */
    private function name(): ?string
    {
    }
}"#,
            r#"<?php
class Repository
{
    /**
     * @return string
     */
    private function name(): ?string
    {
    }
}"#,
        );
    }

    #[test]
    fn removes_a_mismatching_param_and_a_mismatching_return_together() {
        assert_rule(
            &RemoveMismatchingTags,
            r#"<?php
class Service
{
    /**
     * @param int $gone
     * @return string
     */
    private function build(Request $request, int $count): array
    {
    }
}"#,
            r#"<?php
class Service
{
    private function build(Request $request, int $count): array
    {
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_param_closure_this_tag() {
        let source = r#"<?php
class Manager
{
    /**
     * @param  string  $driver
     *
     * @param-closure-this  $this  $callback
     *
     * @return $this
     */
    public function extend($driver, Closure $callback)
    {
    }
}"#;
        assert_rule(&RemoveMismatchingTags, source, source);
    }
}
