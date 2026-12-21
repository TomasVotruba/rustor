//! Folds the `json_decode($json) !== null && json_last_error() ===
//! JSON_ERROR_NONE` validity check into the `json_validate($json)` call PHP
//! 8.3 added for it. The `associative` argument is dropped; a depth is kept
//! only as an in-range integer literal and flags only as
//! `JSON_INVALID_UTF8_IGNORE`, the one flag `json_validate()` accepts.

use std::collections::HashMap;

use php_parser::ast::{Arena, ExprBinaryNotIdentical, ExprFunctionCall, Node};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{comment_text, leading_token, replace, token_comments};

const JSON_MAX_DEPTH: i64 = 0x7FFF_FFFF;

/// The `json_decode()` parameters in positional order.
const PARAMETER_NAMES: [&str; 4] = ["json", "associative", "depth", "flags"];

/// Replaces the `json_decode()`/`json_last_error()` check with
/// `json_validate()`.
#[derive(Default)]
pub struct JsonValidate {
    pub php_version: Option<Version>,
}

impl JsonValidate {
    pub fn new(php_version: Option<Version>) -> Self {
        JsonValidate { php_version }
    }
}

impl Rule for JsonValidate {
    fn name(&self) -> &'static str {
        "json-validate"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["json_decode"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 3)))
        {
            return false;
        }
        let mut changed = false;
        replace(root, &mut |node| {
            let replacement = as_json_validate(context.arena, node);
            changed |= replacement.is_some();
            replacement
        });
        changed
    }
}

/// The `json_validate()` call a validity check collapses to.
fn as_json_validate<'a>(arena: &'a Arena, node: &mut Node<'a>) -> Option<Node<'a>> {
    let (call_on_left, associative) = plan(node)?;
    let Node::ExprBinaryBooleanAnd(boolean_and) = node else {
        return None;
    };
    let Some(Node::ExprBinaryNotIdentical(not_identical)) = &mut boolean_and.left else {
        return None;
    };
    let (mut call_node, null_operand) = if call_on_left {
        (not_identical.left.take()?, not_identical.right.as_ref()?)
    } else {
        (not_identical.right.take()?, not_identical.left.as_ref()?)
    };
    if !call_on_left {
        funccall::adopt_leading_trivia(arena, &mut call_node, null_operand);
    }
    if let Node::ExprFunctionCall(call) = &mut call_node {
        if let Some(index) = associative {
            remove_argument(arena, call, index);
        }
        funccall::rename(arena, call, "json_validate");
    }
    Some(call_node)
}

/// Checks a validity check, returning whether the call sits on the left of
/// the `!==` and the index of the associative argument to drop.
fn plan(node: &Node<'_>) -> Option<(bool, Option<usize>)> {
    let Node::ExprBinaryBooleanAnd(boolean_and) = node else {
        return None;
    };
    let Some(Node::ExprBinaryNotIdentical(not_identical)) = &boolean_and.left else {
        return None;
    };
    let (call_node, call_on_left) = decode_call(not_identical)?;
    let Some(Node::ExprBinaryIdentical(identical)) = &boolean_and.right else {
        return None;
    };
    if !is_no_error_check(identical.left.as_ref()?, identical.right.as_ref()?) {
        return None;
    }
    // every comment of the check must sit inside the kept call
    if comment_text(node) != comment_text(call_node) {
        return None;
    }
    let Node::ExprFunctionCall(call) = call_node else {
        return None;
    };
    let positions = argument_positions(call)?;
    if !valid_arguments(call, &positions) {
        return None;
    }
    let associative = positions.get("associative").copied();
    if let Some(index) = associative
        && !can_remove_argument(call, index)
    {
        return None;
    }
    Some((call_on_left, associative))
}

/// Matches `json_decode(...) !== null` in either operand order.
fn decode_call<'t, 'a>(comparison: &'t ExprBinaryNotIdentical<'a>) -> Option<(&'t Node<'a>, bool)> {
    let (left, right) = (comparison.left.as_ref()?, comparison.right.as_ref()?);
    if named_call(left, "json_decode").is_some() && funccall::is_constant(right, "null") {
        return Some((left, true));
    }
    if named_call(right, "json_decode").is_some() && funccall::is_constant(left, "null") {
        return Some((right, false));
    }
    None
}

/// Matches `json_last_error() === JSON_ERROR_NONE` in either operand order.
fn is_no_error_check(left: &Node<'_>, right: &Node<'_>) -> bool {
    let is_call = |node: &Node<'_>| {
        named_call(node, "json_last_error").is_some_and(|call| call.args.as_deref().unwrap_or_default().is_empty())
    };
    (is_call(left) && is_constant_named(right, "JSON_ERROR_NONE"))
        || (is_call(right) && is_constant_named(left, "JSON_ERROR_NONE"))
}

/// Whether a node fetches the constant, matched case-sensitively.
fn is_constant_named(node: &Node<'_>, name: &str) -> bool {
    let Node::ExprConstFetch(const_fetch) = node else {
        return false;
    };
    funccall::single_name_part(const_fetch.r#const.as_ref()).is_some_and(|part| text(part.value) == name)
}

/// Matches a call to a global function by name, whatever its arguments.
fn named_call<'t, 'a>(node: &'t Node<'a>, name: &str) -> Option<&'t ExprFunctionCall<'a>> {
    let Node::ExprFunctionCall(call) = node else {
        return None;
    };
    let part = funccall::single_name_part(call.function.as_ref())?;
    text(part.value).eq_ignore_ascii_case(name).then_some(&**call)
}

/// Maps each `json_decode()` parameter passed to its argument index. A spread
/// argument, an unknown name or a trailing comma is rejected.
fn argument_positions(call: &ExprFunctionCall<'_>) -> Option<HashMap<String, usize>> {
    let arguments = call.args.as_deref().unwrap_or_default();
    let separators = call.separator_tkns.as_deref().unwrap_or_default();
    if arguments.is_empty() || separators.len() >= arguments.len() {
        return None;
    }

    let mut positions = HashMap::new();
    for (index, argument) in arguments.iter().enumerate() {
        let Node::Argument(argument) = argument else {
            return None;
        };
        if argument.variadic_tkn.is_some() || argument.ampersand_tkn.is_some() || argument.placeholder_tkn.is_some() {
            return None;
        }
        let name = match &argument.name {
            None => (*PARAMETER_NAMES.get(index)?).to_string(),
            Some(Node::Identifier(identifier)) => text(identifier.value).to_string(),
            Some(_) => return None,
        };
        if !PARAMETER_NAMES.contains(&name.as_str()) || positions.contains_key(&name) {
            return None;
        }
        positions.insert(name, index);
    }
    positions.contains_key("json").then_some(positions)
}

/// Mirrors what `json_validate()` accepts: a depth between 1 and the maximum,
/// and no flag but `JSON_INVALID_UTF8_IGNORE`.
fn valid_arguments(call: &ExprFunctionCall<'_>, positions: &HashMap<String, usize>) -> bool {
    let expression = |index: usize| match call.args.as_deref().unwrap_or_default().get(index) {
        Some(Node::Argument(argument)) => argument.expr.as_ref(),
        _ => None,
    };
    if let Some(&index) = positions.get("depth") {
        let Some(Node::ScalarLnumber(number)) = expression(index) else {
            return false;
        };
        if !parse_int(text(number.value)).is_some_and(|depth| depth > 0 && depth <= JSON_MAX_DEPTH) {
            return false;
        }
    }
    if let Some(&index) = positions.get("flags")
        && !expression(index).is_some_and(|flags| is_constant_named(flags, "JSON_INVALID_UTF8_IGNORE"))
    {
        return false;
    }
    true
}

/// Whether one argument can be dropped without losing a comment.
fn can_remove_argument(call: &ExprFunctionCall<'_>, index: usize) -> bool {
    let arguments = call.args.as_deref().unwrap_or_default();
    let separators = call.separator_tkns.as_deref().unwrap_or_default();
    if arguments.len() == 1 || !comment_text(&arguments[index]).is_empty() {
        return false;
    }
    if index == arguments.len() - 1 {
        return token_comments(separators.get(index - 1).copied()).is_empty();
    }
    token_comments(separators.get(index).copied()).is_empty()
        && token_comments(leading_token(&arguments[index + 1])).is_empty()
}

/// Drops one argument and the separator next to it. The argument after it
/// takes over its leading whitespace, so the list keeps its spacing.
fn remove_argument<'a>(arena: &'a Arena, call: &mut ExprFunctionCall<'a>, index: usize) {
    let (Some(arguments), Some(separators)) = (call.args.as_mut(), call.separator_tkns.as_mut()) else {
        return;
    };
    if index == arguments.len() - 1 {
        arguments.truncate(index);
        separators.truncate(index - 1);
        return;
    }
    let removed = arguments.remove(index);
    funccall::adopt_leading_trivia(arena, &mut arguments[index], &removed);
    separators.remove(index);
}

/// Parses an integer literal the way Go's `strconv.ParseInt(s, 0, 64)` does:
/// a `0x`, `0b`, `0o` or `0` prefix picks the base, underscores are allowed.
fn parse_int(literal: &str) -> Option<i64> {
    let digits = literal.replace('_', "");
    let lower = digits.to_ascii_lowercase();
    let (radix, rest) = if let Some(rest) = lower.strip_prefix("0x") {
        (16, rest)
    } else if let Some(rest) = lower.strip_prefix("0b") {
        (2, rest)
    } else if let Some(rest) = lower.strip_prefix("0o") {
        (8, rest)
    } else if lower.len() > 1 && lower.starts_with('0') {
        (8, &lower[1..])
    } else {
        (10, lower.as_str())
    };
    if rest.is_empty() || !rest.chars().all(|character| character.is_digit(radix)) {
        return None;
    }
    i64::from_str_radix(rest, radix).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&JsonValidate::default(), source, expected);
    }

    fn unchanged(source: &str) {
        check(source, source);
    }

    #[test]
    fn rewrites_the_plain_check() {
        check(
            "<?php if (json_decode($json) !== null && json_last_error() === JSON_ERROR_NONE) {}",
            "<?php if (json_validate($json)) {}",
        );
    }

    #[test]
    fn drops_the_associative_argument() {
        check(
            "<?php if (json_decode($json, true) !== null && json_last_error() === JSON_ERROR_NONE) {}",
            "<?php if (json_validate($json)) {}",
        );
    }

    #[test]
    fn keeps_a_literal_depth() {
        check(
            "<?php if (json_decode($json, true, 512) !== null && json_last_error() === JSON_ERROR_NONE) {}",
            "<?php if (json_validate($json, 512)) {}",
        );
    }

    #[test]
    fn keeps_the_invalid_utf8_ignore_flag() {
        check(
            "<?php if (json_decode($json, true, 3, JSON_INVALID_UTF8_IGNORE) !== null && json_last_error() === JSON_ERROR_NONE) {}",
            "<?php if (json_validate($json, 3, JSON_INVALID_UTF8_IGNORE)) {}",
        );
    }

    #[test]
    fn rewrites_yoda_comparisons() {
        check(
            "<?php if (null !== json_decode($json) && JSON_ERROR_NONE === json_last_error()) {}",
            "<?php if (json_validate($json)) {}",
        );
    }

    #[test]
    fn drops_a_named_associative_argument() {
        check(
            "<?php if (json_decode(json: $json, associative: true) !== null && json_last_error() === JSON_ERROR_NONE) {}",
            "<?php if (json_validate(json: $json)) {}",
        );
    }

    #[test]
    fn drops_a_named_associative_argument_written_first() {
        check(
            "<?php if (json_decode(associative: true, json: $json) !== null && json_last_error() === JSON_ERROR_NONE) {}",
            "<?php if (json_validate(json: $json)) {}",
        );
    }

    #[test]
    fn rewrites_an_inline_string() {
        check(
            "<?php if (json_decode('{\"a\":1}', true) !== null && json_last_error() === JSON_ERROR_NONE) {}",
            "<?php if (json_validate('{\"a\":1}')) {}",
        );
    }

    #[test]
    fn rewrites_an_elseif_condition() {
        check(
            "<?php\nif ($flag) {\n} elseif (json_decode($config, true) !== null && json_last_error() === JSON_ERROR_NONE) {\n}",
            "<?php\nif ($flag) {\n} elseif (json_validate($config)) {\n}",
        );
    }

    #[test]
    fn leaves_a_negative_depth_untouched() {
        unchanged("<?php if (json_decode($json, true, -2) !== null && json_last_error() === JSON_ERROR_NONE) {}");
    }

    #[test]
    fn leaves_a_variable_depth_untouched() {
        unchanged("<?php if (json_decode($json, true, $depth) !== null && json_last_error() === JSON_ERROR_NONE) {}");
    }

    #[test]
    fn leaves_another_flag_untouched() {
        unchanged(
            "<?php if (json_decode(json: $json, associative: true, depth: 512, flags: 1) !== null && json_last_error() === JSON_ERROR_NONE) {}",
        );
    }

    #[test]
    fn leaves_a_loose_comparison_untouched() {
        unchanged("<?php if (json_decode($json) != null && json_last_error() === JSON_ERROR_NONE) {}");
    }

    #[test]
    fn leaves_another_error_constant_untouched() {
        unchanged("<?php if (json_decode($json) !== null && json_last_error() === JSON_ERROR_SYNTAX) {}");
    }

    #[test]
    fn leaves_swapped_conjuncts_untouched() {
        unchanged("<?php if (json_last_error() === JSON_ERROR_NONE && json_decode($json) !== null) {}");
    }

    #[test]
    fn leaves_a_commented_check_untouched() {
        unchanged("<?php if (json_decode($json) !== null && /* valid */ json_last_error() === JSON_ERROR_NONE) {}");
    }

    #[test]
    fn leaves_a_spread_argument_untouched() {
        unchanged("<?php if (json_decode(...$args) !== null && json_last_error() === JSON_ERROR_NONE) {}");
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php if (json_decode($json) !== null && json_last_error() === JSON_ERROR_NONE) {}";
        assert_rule(&JsonValidate::new(Some(Version::new(8, 2))), source, source);
    }
}
