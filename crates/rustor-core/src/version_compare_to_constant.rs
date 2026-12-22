//! Replaces `version_compare(PHP_VERSION, '5.3.0', '<')` with `PHP_VERSION_ID < 50300`. The two agree for a
//! release such as 8.1.2, but not for a build whose PHP_VERSION carries a suffix (8.1.2-dev, 8.1.2-1ubuntu):
//! version_compare() orders it apart from 8.1.2, PHP_VERSION_ID does not. So only a version below the
//! project's minimum PHP version is rewritten - every runtime is then past it in full, and both spellings
//! answer the same.

use std::cell::RefCell;
use std::collections::HashSet;

use php_parser::ast::{
    Arena, ExprBinaryGreater, ExprBinaryGreaterOrEqual, ExprBinaryIdentical, ExprBinaryNotIdentical, ExprBinarySmaller,
    ExprBinarySmallerOrEqual, ExprConstFetch, IntoNode, Name, Node, ScalarLnumber, Vec,
};
use php_parser::token::{Token, TokenId};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{name_part, text};
use rustor_base::rule::internal::nodewalk::{
    comment_text, leading_token, replace_with_parent, set_leading_trivia, token_comments,
};
use rustor_base::rule::internal::tokens::{self, Trivia};
use rustor_base::rule::internal::{funccall, precedence};

/// The operator a version_compare() operator maps to: its token, text and precedence level.
fn comparison(operator: &str) -> Option<(TokenId, &'static str, u8)> {
    Some(match operator {
        "=" | "==" | "eq" => (TokenId::T_IS_IDENTICAL, "===", precedence::EQUALITY),
        "!=" | "<>" | "ne" => (TokenId::T_IS_NOT_IDENTICAL, "!==", precedence::EQUALITY),
        ">" | "gt" => (TokenId::char(b'>'), ">", precedence::RELATIONAL),
        "<" | "lt" => (TokenId::char(b'<'), "<", precedence::RELATIONAL),
        ">=" | "ge" => (TokenId::T_IS_GREATER_OR_EQUAL, ">=", precedence::RELATIONAL),
        "<=" | "le" => (TokenId::T_IS_SMALLER_OR_EQUAL, "<=", precedence::RELATIONAL),
        _ => return None,
    })
}

/// Replaces a PHP_VERSION version_compare() with a PHP_VERSION_ID comparison.
#[derive(Default)]
pub struct VersionCompareToConstant {
    php_version: Option<Version>,
}

impl VersionCompareToConstant {
    pub fn new(php_version: Option<Version>) -> Self {
        VersionCompareToConstant { php_version }
    }
}

/// A rewrite worked out for one call.
struct Plan {
    operator: (TokenId, &'static str, u8),
    version_id: String,
    /// Whether PHP_VERSION is the first argument, so PHP_VERSION_ID goes left.
    version_first: bool,
}

impl Rule for VersionCompareToConstant {
    fn name(&self) -> &'static str {
        "version-compare-to-constant"
    }

    /// Without a known project PHP version nothing is provably past, so nothing is rewritten.
    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let Some(php_version) = self.php_version else {
            return false;
        };
        let arena = context.arena;
        let mut changed = false;
        // slots whose comparison needs brackets under their parent
        let bracketed: RefCell<HashSet<usize>> = RefCell::new(HashSet::new());
        replace_with_parent(
            root,
            &mut |node, parent| {
                let Some(plan) = plan(node, &php_version) else {
                    return false;
                };
                if precedence::needs_brackets(parent, plan.operator.2) {
                    bracketed.borrow_mut().insert(slot_address(node));
                }
                true
            },
            &mut |node| {
                let wrap = bracketed.borrow_mut().remove(&slot_address(node));
                let plan = plan(node, &php_version)?;
                let trivia = leading_token(node).and_then(|leading| leading.free_floating);
                let replacement = build(arena, &plan, trivia);
                changed = true;
                Some(if wrap {
                    precedence::wrap(arena, replacement)
                } else {
                    replacement
                })
            },
        );
        changed
    }
}

fn slot_address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node) as usize
}

fn plan(node: &Node<'_>, php_version: &Version) -> Option<Plan> {
    let call = funccall::named(node, "version_compare", 3)?;
    // a comment inside the call goes with it
    if comment_text(node) != token_comments(leading_token(node)) {
        return None;
    }
    let arguments: std::vec::Vec<&Node<'_>> = call
        .args
        .iter()
        .flatten()
        .filter_map(|argument| match argument {
            Node::Argument(argument) => argument.expr.as_ref(),
            _ => None,
        })
        .collect();
    let [first, second, operator] = arguments.as_slice() else {
        return None;
    };
    let operator = comparison(literal(operator)?)?;
    let (version, version_first) = if is_php_version(first) {
        (second, true)
    } else if is_php_version(second) {
        (first, false)
    } else {
        return None;
    };
    // As in Rector: a short or suffixed version, e.g. "7.4" or "8.0.0-dev", sorts below "7.4.0" in
    // version_compare(), so only the operators that answer the same either way are replaced
    if !is_full_version(literal(version)?) {
        let safe = if version_first { ["<", ">="] } else { [">", "<="] };
        if !safe.contains(&operator.1) {
            return None;
        }
    }
    let version_id = version_id(version, php_version)?;
    Some(Plan {
        operator,
        version_id,
        version_first,
    })
}

fn build<'a>(arena: &'a Arena, plan: &Plan, trivia: Trivia<'a>) -> Node<'a> {
    let number_token = tokens::token(arena, TokenId::T_LNUMBER, &plan.version_id);
    let number = ScalarLnumber {
        number_tkn: Some(number_token),
        value: number_token.value,
        ..Default::default()
    }
    .node(arena);
    let (mut left, mut right) = if plan.version_first {
        (php_version_id(arena), number)
    } else {
        (number, php_version_id(arena))
    };
    set_leading_trivia(arena, &mut left, trivia);
    set_leading_trivia(arena, &mut right, tokens::whitespace(arena, " "));
    let (id, operator_text, _) = plan.operator;
    let op_tkn: Option<&'a Token<'a>> = Some(tokens::with_trivia(
        arena,
        tokens::token(arena, id, operator_text),
        tokens::whitespace(arena, " "),
    ));
    let (left, right) = (Some(left), Some(right));
    match operator_text {
        "===" => ExprBinaryIdentical {
            left,
            op_tkn,
            right,
            ..Default::default()
        }
        .node(arena),
        "!==" => ExprBinaryNotIdentical {
            left,
            op_tkn,
            right,
            ..Default::default()
        }
        .node(arena),
        ">" => ExprBinaryGreater {
            left,
            op_tkn,
            right,
            ..Default::default()
        }
        .node(arena),
        "<" => ExprBinarySmaller {
            left,
            op_tkn,
            right,
            ..Default::default()
        }
        .node(arena),
        ">=" => ExprBinaryGreaterOrEqual {
            left,
            op_tkn,
            right,
            ..Default::default()
        }
        .node(arena),
        _ => ExprBinarySmallerOrEqual {
            left,
            op_tkn,
            right,
            ..Default::default()
        }
        .node(arena),
    }
}

/// The PHP_VERSION_ID number of a version literal the project has fully left behind: 1 to 3 numeric parts, the
/// last one may carry a `-` suffix, below the minimum major.minor.
fn version_id(node: &Node<'_>, php_version: &Version) -> Option<String> {
    let text = literal(node)?;
    let parts: std::vec::Vec<&str> = text.split('.').collect();
    if parts.len() > 3 {
        return None;
    }
    let mut numbers = [0u64; 3];
    for (index, part) in parts.iter().enumerate() {
        // a pre-release suffix, e.g. "8.0.0-dev", counts as its release, as in Rector: the version is past anyway
        let part = match part.split_once('-') {
            Some((number, suffix)) if index == parts.len() - 1 && !suffix.is_empty() => number,
            _ => part,
        };
        if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) || part.len() > 4 {
            return None;
        }
        let number: u64 = part.parse().ok()?;
        if index > 0 && number >= 100 {
            return None;
        }
        numbers[index] = number;
    }
    let (major, minor) = (numbers[0], numbers[1]);
    if major > php_version.major || (major == php_version.major && minor >= php_version.minor) {
        return None;
    }
    Some((major * 10000 + minor * 100 + numbers[2]).to_string())
}

/// Whether the version has exactly three numeric parts, e.g. "7.4.0".
fn is_full_version(version: &str) -> bool {
    let parts: std::vec::Vec<&str> = version.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
}

/// The content of a plain quoted string without escapes or interpolation.
fn literal<'a>(node: &Node<'a>) -> Option<&'a str> {
    let Node::ScalarString(scalar) = node else {
        return None;
    };
    if scalar.minus_tkn.is_some() {
        return None;
    }
    let raw = text(scalar.value);
    let bytes = raw.as_bytes();
    if bytes.len() < 2 || bytes[0] != bytes[bytes.len() - 1] || (bytes[0] != b'\'' && bytes[0] != b'"') {
        return None;
    }
    let content = &raw[1..raw.len() - 1];
    if content.contains(['\\', '$', '\'', '"']) {
        return None;
    }
    Some(content)
}

/// Whether the node is the global PHP_VERSION constant.
fn is_php_version(node: &Node<'_>) -> bool {
    let Node::ExprConstFetch(fetch) = node else {
        return false;
    };
    funccall::single_name_part(fetch.r#const.as_ref()).is_some_and(|part| text(part.value) == "PHP_VERSION")
}

fn php_version_id(arena: &Arena) -> Node<'_> {
    let mut parts = Vec::new_in(arena);
    parts.push(name_part(arena, "PHP_VERSION_ID", None));
    ExprConstFetch {
        r#const: Some(
            Name {
                parts: Some(parts),
                ..Default::default()
            }
            .node(arena),
        ),
        ..Default::default()
    }
    .node(arena)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(
            &VersionCompareToConstant::new(Some(Version::new(8, 1))),
            source,
            expected,
        );
    }

    #[test]
    fn applies_without_version() {
        let source = "<?php\n$old = version_compare(PHP_VERSION, '5.3.0', '<');";
        assert_rule(&VersionCompareToConstant::default(), source, source);
    }

    #[test]
    fn replaces_a_past_version_comparison() {
        check(
            "<?php\nif (version_compare(PHP_VERSION, '5.3.0', '<')) {\n}",
            "<?php\nif (PHP_VERSION_ID < 50300) {\n}",
        );
    }

    #[test]
    fn maps_word_operators_and_keeps_the_operand_order() {
        check(
            "<?php\n$old = version_compare('7.4', PHP_VERSION, 'gt');\n$same = version_compare(\\PHP_VERSION, \"5.6.40\", 'eq');",
            "<?php\n$old = 70400 > PHP_VERSION_ID;\n$same = PHP_VERSION_ID === 50640;",
        );
    }

    #[test]
    fn parenthesizes_under_a_tighter_operator() {
        check(
            "<?php\n$old = !version_compare(PHP_VERSION, '7.0', '>=');",
            "<?php\n$old = !(PHP_VERSION_ID >= 70000);",
        );
    }

    #[test]
    fn keeps_a_version_the_project_may_run_on() {
        check(
            "<?php\n$new = version_compare(PHP_VERSION, '8.1.0', '>=');\n$newer = version_compare(PHP_VERSION, '8.2', '<');",
            "<?php\n$new = version_compare(PHP_VERSION, '8.1.0', '>=');\n$newer = version_compare(PHP_VERSION, '8.2', '<');",
        );
    }

    #[test]
    fn replaces_a_past_version_with_a_suffix() {
        check(
            "<?php\n$old = version_compare(PHP_VERSION, '5.3.0-dev', '<');",
            "<?php\n$old = PHP_VERSION_ID < 50300;",
        );
    }

    #[test]
    fn keeps_a_short_version_under_an_operator_it_answers_differently() {
        let source = "<?php\n$a = version_compare(PHP_VERSION, '5.3', '>');\n$b = version_compare('5.3', PHP_VERSION, 'eq');\n$c = version_compare(PHP_VERSION, '8.0.0-dev', '!=');";
        check(source, source);
    }

    #[test]
    fn keeps_a_version_with_a_suffix_not_on_its_last_part() {
        check(
            "<?php\n$old = version_compare(PHP_VERSION, '5.3-dev.1', '<');",
            "<?php\n$old = version_compare(PHP_VERSION, '5.3-dev.1', '<');",
        );
    }

    #[test]
    fn keeps_a_non_literal_version_or_operator() {
        check(
            "<?php\n$old = version_compare(PHP_VERSION, self::MIN, '<');\n$other = version_compare(PHP_VERSION, '5.3', $operator);",
            "<?php\n$old = version_compare(PHP_VERSION, self::MIN, '<');\n$other = version_compare(PHP_VERSION, '5.3', $operator);",
        );
    }

    #[test]
    fn keeps_a_comparison_of_another_version() {
        check(
            "<?php\n$old = version_compare($this->version, '5.3.0', '<');",
            "<?php\n$old = version_compare($this->version, '5.3.0', '<');",
        );
    }

    #[test]
    fn keeps_a_call_carrying_a_comment() {
        check(
            "<?php\n$old = version_compare(PHP_VERSION, /* min */ '5.3', '<');",
            "<?php\n$old = version_compare(PHP_VERSION, /* min */ '5.3', '<');",
        );
    }
}
