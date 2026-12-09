//! Renames a `@param` variable that is a near-match typo of one of the
//! method's real parameters - a difference of case, a plural, a missing, extra
//! or swapped letter, or a snake/camel spelling - to that parameter's exact
//! name. Only unambiguous mappings are renamed, and a method with a single
//! parameter and a single `@param` is left to correct-param-tag-name.

use std::collections::HashMap;

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::nearmatch::is_near_match;
use rustor_base::rule::internal::nodewalk;

/// Repairs misspelled `@param` variables.
pub struct CorrectNearMatchParamTagName;

impl Rule for CorrectNearMatchParamTagName {
    fn name(&self) -> &'static str {
        "correct-near-match-param-tag-name"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            let Node::StmtClassMethod(method) = node else {
                return true;
            };
            let parameter_names = declared_parameter_names(method.params.as_deref().unwrap_or_default());
            if parameter_names.is_empty() {
                return true;
            }
            let Some(carrier) = docblock::leading_token_mut(method) else {
                return true;
            };
            let Some((doc_index, comment)) = docblock::doc_comment(Some(*carrier)) else {
                return true;
            };
            if let Some(new_value) = correct_near_match_names(comment, &parameter_names) {
                docblock::update(arena, carrier, doc_index, &new_value);
                changed = true;
            }
            true
        });
        changed
    }
}

/// The docblock with every `@param` variable that maps unambiguously to one
/// parameter renamed, or none when nothing changes.
fn correct_near_match_names(comment: &str, parameter_names: &[String]) -> Option<String> {
    let param_tags = docblock::parse(comment).params;

    // a lone parameter with a lone `@param` is correct-param-tag-name's shape
    if parameter_names.len() == 1 && param_tags.len() == 1 {
        return None;
    }

    let documented: Vec<&str> = param_tags.iter().map(|tag| tag.name.as_str()).collect();

    // map each stale tag to the single parameter it near-matches, counting how
    // many stale tags claim each parameter
    let mut renames: HashMap<&str, &str> = HashMap::new();
    let mut claims: HashMap<&str, usize> = HashMap::new();
    for param_tag in &param_tags {
        if parameter_names.contains(&param_tag.name) {
            continue;
        }
        let Some(target) = sole_near_match(&param_tag.name, parameter_names) else {
            continue;
        };
        if documented.contains(&target) {
            continue;
        }
        renames.insert(&param_tag.name, target);
        *claims.entry(target).or_default() += 1;
    }

    let mut lines: Vec<String> = comment.split('\n').map(str::to_string).collect();
    let mut changed = false;
    for line in &mut lines {
        let Some(param_tag) = docblock::parse_param_line(line) else {
            continue;
        };
        let Some(target) = renames.get(param_tag.name.as_str()) else {
            continue;
        };
        if claims.get(target) != Some(&1) {
            continue;
        }
        *line = line.replacen(&param_tag.name, target, 1);
        changed = true;
    }
    changed.then(|| lines.join("\n"))
}

/// The one parameter a stale `@param` variable near-matches, none when it
/// near-matches none or several.
fn sole_near_match<'n>(name: &str, parameter_names: &'n [String]) -> Option<&'n str> {
    let mut matched = None;
    for parameter_name in parameter_names {
        if !is_near_match(name, parameter_name) {
            continue;
        }
        if matched.is_some() {
            return None;
        }
        matched = Some(parameter_name.as_str());
    }
    matched
}

/// The method's parameter names in order, each with its leading `$`.
fn declared_parameter_names(parameters: &[Node<'_>]) -> Vec<String> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn renames_a_case_only_typo() {
        assert_rule(
            &CorrectNearMatchParamTagName,
            r#"<?php
class Service
{
    /**
     * @param ScopingService $scopingservice
     * @param int $limit
     */
    public function run(ScopingService $scopingService, int $limit)
    {
    }
}"#,
            r#"<?php
class Service
{
    /**
     * @param ScopingService $scopingService
     * @param int $limit
     */
    public function run(ScopingService $scopingService, int $limit)
    {
    }
}"#,
        );
    }

    #[test]
    fn renames_a_plural_to_the_singular_parameter_keeping_description() {
        assert_rule(
            &CorrectNearMatchParamTagName,
            r#"<?php
class Service
{
    /**
     * @param Guest[] $guests the guest to add
     * @param bool $notify
     */
    public function add(array $guest, bool $notify)
    {
    }
}"#,
            r#"<?php
class Service
{
    /**
     * @param Guest[] $guest the guest to add
     * @param bool $notify
     */
    public function add(array $guest, bool $notify)
    {
    }
}"#,
        );
    }

    #[test]
    fn renames_missing_and_swapped_letters() {
        assert_rule(
            &CorrectNearMatchParamTagName,
            r#"<?php
class Service
{
    /**
     * @param string $intrface_name
     * @param string $countryIs
     */
    public function find($interface_name, $countryIso)
    {
    }
}"#,
            r#"<?php
class Service
{
    /**
     * @param string $interface_name
     * @param string $countryIso
     */
    public function find($interface_name, $countryIso)
    {
    }
}"#,
        );
    }

    #[test]
    fn renames_a_snake_case_spelling() {
        assert_rule(
            &CorrectNearMatchParamTagName,
            r#"<?php
class Service
{
    /**
     * @param \DateTime $startdate
     * @param string $paymentcontract_uuid
     */
    public function book($start_date, $payment_contract_uuid)
    {
    }
}"#,
            r#"<?php
class Service
{
    /**
     * @param \DateTime $start_date
     * @param string $payment_contract_uuid
     */
    public function book($start_date, $payment_contract_uuid)
    {
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_tag_near_matching_an_already_documented_parameter() {
        assert_rule(
            &CorrectNearMatchParamTagName,
            r#"<?php
class Service
{
    /**
     * @param int $guest
     * @param int $guests
     */
    public function add($guest, $notify)
    {
    }
}"#,
            r#"<?php
class Service
{
    /**
     * @param int $guest
     * @param int $guests
     */
    public function add($guest, $notify)
    {
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_tag_near_matching_several_parameters() {
        assert_rule(
            &CorrectNearMatchParamTagName,
            r#"<?php
class Service
{
    /**
     * @param int $item
     */
    public function add($items, $itemx)
    {
    }
}"#,
            r#"<?php
class Service
{
    /**
     * @param int $item
     */
    public function add($items, $itemx)
    {
    }
}"#,
        );
    }

    #[test]
    fn leaves_two_stale_tags_claiming_the_same_parameter() {
        assert_rule(
            &CorrectNearMatchParamTagName,
            r#"<?php
class Service
{
    /**
     * @param int $guests
     * @param int $guestt
     */
    public function add($guest, $notify)
    {
    }
}"#,
            r#"<?php
class Service
{
    /**
     * @param int $guests
     * @param int $guestt
     */
    public function add($guest, $notify)
    {
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_stale_tag_matching_no_parameter() {
        assert_rule(
            &CorrectNearMatchParamTagName,
            r#"<?php
class Service
{
    /**
     * @param int $roomres_id
     * @param int $limit
     */
    public function add($room_reservation, $limit)
    {
    }
}"#,
            r#"<?php
class Service
{
    /**
     * @param int $roomres_id
     * @param int $limit
     */
    public function add($room_reservation, $limit)
    {
    }
}"#,
        );
    }

    #[test]
    fn leaves_the_single_parameter_shape_to_correct_param_tag_name() {
        assert_rule(
            &CorrectNearMatchParamTagName,
            r#"<?php
class Service
{
    /**
     * @param int $guests
     */
    public function add($guest)
    {
    }
}"#,
            r#"<?php
class Service
{
    /**
     * @param int $guests
     */
    public function add($guest)
    {
    }
}"#,
        );
    }
}
