//! Renames the variable of a method's single `@param` tag to the method's sole
//! parameter when the two differ, keeping the documented type and description.
//! Several tags or several parameters are left to remove-mismatching-tags.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::nodewalk;

/// Repairs the stale variable of a lone `@param` tag.
pub struct CorrectParamTagName;

impl Rule for CorrectParamTagName {
    fn name(&self) -> &'static str {
        "correct-param-tag-name"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            let Node::StmtClassMethod(method) = node else {
                return true;
            };
            let Some(parameter_name) = sole_parameter_name(method.params.as_deref()) else {
                return true;
            };
            let Some(carrier) = docblock::leading_token_mut(method) else {
                return true;
            };
            let Some((doc_index, comment)) = docblock::doc_comment(Some(*carrier)) else {
                return true;
            };
            if let Some(new_value) = correct_sole_param_name(comment, &parameter_name) {
                docblock::update(arena, carrier, doc_index, &new_value);
                changed = true;
            }
            true
        });
        changed
    }
}

/// The docblock with its only `@param` tag renamed to the parameter, or none
/// when it carries no such tag, several, or the name already matches.
fn correct_sole_param_name(comment: &str, parameter_name: &str) -> Option<String> {
    let mut lines: Vec<String> = comment.split('\n').map(str::to_string).collect();
    let mut param_line = None;
    for (index, line) in lines.iter().enumerate() {
        if docblock::parse_param_line(line).is_none() {
            continue;
        }
        if param_line.is_some() {
            return None;
        }
        param_line = Some(index);
    }
    let index = param_line?;
    let param = docblock::parse_param_line(&lines[index])?;
    if param.name.is_empty() || param.name == parameter_name {
        return None;
    }
    let renamed = rename_variable(&lines[index], &param.name, parameter_name);
    if renamed == lines[index] {
        return None;
    }
    lines[index] = renamed;
    Some(lines.join("\n"))
}

/// Swaps the first occurrence of old_name ending at a word boundary for
/// new_name, leaving later mentions in the description alone.
fn rename_variable(line: &str, old_name: &str, new_name: &str) -> String {
    let bytes = line.as_bytes();
    let mut start = 0;
    while let Some(offset) = line[start..].find(old_name) {
        let found = start + offset;
        let end = found + old_name.len();
        let before = end.checked_sub(1).and_then(|index| bytes.get(index)).copied();
        let after = bytes.get(end).copied();
        if before.is_some_and(is_word) != after.is_some_and(is_word) {
            return format!("{}{}{}", &line[..found], new_name, &line[end..]);
        }
        start = found + old_name.chars().next().map_or(1, char::len_utf8);
    }
    line.to_string()
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// The name of a method's only parameter, with its leading `$`.
fn sole_parameter_name(parameters: Option<&[Node<'_>]>) -> Option<String> {
    let [Node::Parameter(parameter)] = parameters? else {
        return None;
    };
    let Some(Node::ExprVariable(variable)) = &parameter.var else {
        return None;
    };
    let Some(Node::Identifier(identifier)) = &variable.name else {
        return None;
    };
    Some(String::from_utf8_lossy(identifier.value.unwrap_or_default()).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn renames_the_lone_stale_param_to_the_single_parameter_keeping_type() {
        assert_rule(
            &CorrectParamTagName,
            r#"<?php
class Service
{
    /**
     * @param boolean $override_room_invoice_tax
     */
    public function setOverrideRoomInvoiceTax($flag = false): void
    {
    }
}"#,
            r#"<?php
class Service
{
    /**
     * @param boolean $flag
     */
    public function setOverrideRoomInvoiceTax($flag = false): void
    {
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_description_while_renaming_the_variable() {
        assert_rule(
            &CorrectParamTagName,
            r#"<?php
class Service
{
    /**
     * @param bool $stale the flag to set
     */
    public function set($flag)
    {
    }
}"#,
            r#"<?php
class Service
{
    /**
     * @param bool $flag the flag to set
     */
    public function set($flag)
    {
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_matching_param_tag_untouched() {
        assert_rule(
            &CorrectParamTagName,
            r#"<?php
class Service
{
    /**
     * @param bool $flag
     */
    public function set($flag)
    {
    }
}"#,
            r#"<?php
class Service
{
    /**
     * @param bool $flag
     */
    public function set($flag)
    {
    }
}"#,
        );
    }

    #[test]
    fn leaves_several_parameters_alone_as_ambiguous() {
        assert_rule(
            &CorrectParamTagName,
            r#"<?php
class Service
{
    /**
     * @param bool $stale
     */
    public function set($first, $second)
    {
    }
}"#,
            r#"<?php
class Service
{
    /**
     * @param bool $stale
     */
    public function set($first, $second)
    {
    }
}"#,
        );
    }

    #[test]
    fn leaves_several_param_tags_alone_as_ambiguous() {
        assert_rule(
            &CorrectParamTagName,
            r#"<?php
class Service
{
    /**
     * @param bool $stale
     * @param int $other
     */
    public function set($flag)
    {
    }
}"#,
            r#"<?php
class Service
{
    /**
     * @param bool $stale
     * @param int $other
     */
    public function set($flag)
    {
    }
}"#,
        );
    }

    #[test]
    fn renames_against_a_promoted_constructor_parameter() {
        assert_rule(
            &CorrectParamTagName,
            r#"<?php
class Service
{
    /**
     * @param LoggerInterface $log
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
}
