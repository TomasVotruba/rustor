//! Rewrites the `strpos() !== false` and `strstr() !== false` idioms (or `=== false`, and the loose
//! `!=`/`==` forms, as Rector does) into the `str_contains()` call PHP 8.0 added for them.

use std::collections::HashSet;

use php_parser::ast::{Arena, ExprFunctionCall, Node};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::{funccall, nodewalk, sideeffect, zerovariable};

/// Replaces the `strpos() !== false` idiom with `str_contains()`.
#[derive(Default)]
pub struct StrposToStrContains {
    php_version: Option<Version>,
}

impl StrposToStrContains {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_version(php_version: Version) -> Self {
        StrposToStrContains {
            php_version: Some(php_version),
        }
    }
}

impl Rule for StrposToStrContains {
    fn name(&self) -> &'static str {
        "strpos-to-str-contains"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["strpos", "strstr"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        apply_with(root, context, self.php_version, &FUNCTIONS)
    }
}

/// The search functions a rule collapses, and whether it leaves an empty string needle alone.
pub(crate) struct Functions {
    pub position: &'static str,
    pub search: &'static str,
    pub skip_empty_needle: bool,
}

const FUNCTIONS: Functions = Functions {
    position: "strpos",
    search: "strstr",
    skip_empty_needle: true,
};

/// Rewrites root in place, collapsing each eligible comparison against `false`, reporting whether it
/// collapsed any.
pub(crate) fn apply_with<'a>(
    root: &mut Node<'a>,
    context: &FileContext<'a>,
    php_version: Option<Version>,
    functions: &Functions,
) -> bool {
    if php_version.is_some_and(|version| version.less(&Version::new(8, 0))) {
        return false;
    }
    let zero_reads = zerovariable::reads(root);
    let mut changed = false;
    nodewalk::replace(root, &mut |node| {
        let replacement = as_str_contains(context.arena, node, &zero_reads, functions);
        changed |= replacement.is_some();
        replacement
    });
    changed
}

/// The call a comparison against `false` collapses to.
fn as_str_contains<'a>(
    arena: &'a Arena,
    node: &mut Node<'a>,
    zero_reads: &HashSet<usize>,
    functions: &Functions,
) -> Option<Node<'a>> {
    let (left, right, negated) = match node {
        Node::ExprBinaryNotIdentical(comparison) => (&mut comparison.left, &mut comparison.right, false),
        Node::ExprBinaryIdentical(comparison) => (&mut comparison.left, &mut comparison.right, true),
        Node::ExprBinaryNotEqual(comparison) => (&mut comparison.left, &mut comparison.right, false),
        Node::ExprBinaryEqual(comparison) => (&mut comparison.left, &mut comparison.right, true),
        _ => return None,
    };
    let (left_node, right_node) = (left.as_ref()?, right.as_ref()?);
    let call_on_left = if eligible_call(left_node, zero_reads, functions) && funccall::is_constant(right_node, "false")
    {
        true
    } else if eligible_call(right_node, zero_reads, functions) && funccall::is_constant(left_node, "false") {
        false
    } else {
        return None;
    };

    let mut call_node = if call_on_left {
        left.take()?
    } else {
        let call_node = right.take()?;
        let mut call_node = call_node;
        if let Some(dropped) = left.as_ref() {
            funccall::adopt_leading_trivia(arena, &mut call_node, dropped);
        }
        call_node
    };
    if let Node::ExprFunctionCall(call) = &mut call_node {
        trim_to_two_arguments(call);
        funccall::rename(arena, call, "str_contains");
    }
    Some(if negated {
        funccall::negated(arena, call_node)
    } else {
        call_node
    })
}

/// Accepts a two-argument position or search call, and a three-argument one whose third argument
/// does not change the answer: a `0` offset (a literal, or a variable only ever set to it) for the
/// position call, or a side-effect-free `before_needle` flag for the search call.
fn eligible_call(node: &Node<'_>, zero_reads: &HashSet<usize>, functions: &Functions) -> bool {
    let skips = |call: &ExprFunctionCall<'_>| functions.skip_empty_needle && has_empty_needle(call);
    for name in [functions.position, functions.search] {
        if funccall::named(node, name, 2).is_some_and(|call| !skips(call)) {
            return true;
        }
    }
    if let Some(call) = funccall::named(node, functions.position, 3)
        && !skips(call)
        && droppable_third(call)
        && argument_expression(call, 2).is_some_and(|offset| is_zero_offset(offset, zero_reads))
    {
        return true;
    }
    if let Some(call) = funccall::named(node, functions.search, 3)
        && !skips(call)
        && droppable_third(call)
        && sideeffect::pure(argument_expression(call, 2))
    {
        return true;
    }
    false
}

fn argument_expression<'t, 'a>(call: &'t ExprFunctionCall<'a>, index: usize) -> Option<&'t Node<'a>> {
    match call.args.as_deref()?.get(index)? {
        Node::Argument(argument) => argument.expr.as_ref(),
        _ => None,
    }
}

/// An empty string literal needle, which Rector leaves alone.
fn has_empty_needle(call: &ExprFunctionCall<'_>) -> bool {
    let Some(Node::ScalarString(literal)) = argument_expression(call, 1) else {
        return false;
    };
    matches!(text(literal.value), "''" | "\"\"")
}

/// Whether the third argument can go without losing a comment or leaving a trailing comma behind.
fn droppable_third(call: &ExprFunctionCall<'_>) -> bool {
    let separators = call.separator_tkns.as_deref().unwrap_or_default();
    if separators.len() != 2 {
        return false;
    }
    let third = call.args.as_deref().unwrap_or_default().get(2);
    nodewalk::token_comments(Some(separators[1])).is_empty()
        && nodewalk::token_comments(call.close_parenthesis_tkn).is_empty()
        && third.is_some_and(|third| nodewalk::comment_text(third).is_empty())
}

/// Drops a third argument, keeping the haystack and needle.
fn trim_to_two_arguments(call: &mut ExprFunctionCall<'_>) {
    if call.args.as_ref().is_none_or(|args| args.len() <= 2) {
        return;
    }
    if let Some(args) = call.args.as_mut() {
        args.truncate(2);
    }
    if let Some(separators) = call.separator_tkns.as_mut() {
        separators.truncate(1);
    }
}

/// A literal `0` offset, or a variable read that can only see one.
fn is_zero_offset(expr: &Node<'_>, zero_reads: &HashSet<usize>) -> bool {
    match expr {
        Node::ExprVariable(_) => zero_reads.contains(&(std::ptr::from_ref(expr.attributes()) as usize)),
        Node::ScalarLnumber(number) => text(number.value) == "0",
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::StrposToStrContains;
    use php_parser::version::Version;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&StrposToStrContains::new(), source, expected);
    }

    #[test]
    fn rewrites_a_not_identical_comparison() {
        check(
            r"<?php if (strpos($haystack, 'needle') !== false) {}",
            r"<?php if (str_contains($haystack, 'needle')) {}",
        );
    }

    #[test]
    fn rewrites_an_identical_comparison_to_a_negation() {
        check(
            r"<?php if (strpos($haystack, 'needle') === false) {}",
            r"<?php if (!str_contains($haystack, 'needle')) {}",
        );
    }

    #[test]
    fn rewrites_a_yoda_comparison() {
        check(
            r"<?php if (false !== strpos($haystack, 'needle')) {}",
            r"<?php if (str_contains($haystack, 'needle')) {}",
        );
    }

    #[test]
    fn rewrites_a_yoda_identical_comparison() {
        check(
            r"<?php if (false === strpos($haystack, 'needle')) {}",
            r"<?php if (!str_contains($haystack, 'needle')) {}",
        );
    }

    #[test]
    fn rewrites_an_uppercase_false() {
        check(
            r"<?php if (strpos($haystack, 'needle') !== FALSE) {}",
            r"<?php if (str_contains($haystack, 'needle')) {}",
        );
    }

    #[test]
    fn rewrites_a_root_qualified_call() {
        check(
            r"<?php if (\strpos($haystack, 'needle') !== false) {}",
            r"<?php if (\str_contains($haystack, 'needle')) {}",
        );
    }

    #[test]
    fn rewrites_inside_an_assignment() {
        check(
            r"<?php $found = strpos($haystack, 'needle') !== false;",
            r"<?php $found = str_contains($haystack, 'needle');",
        );
    }

    #[test]
    fn rewrites_a_negation_inside_an_assignment() {
        check(
            r"<?php $missing = strpos($haystack, 'needle') === false;",
            r"<?php $missing = !str_contains($haystack, 'needle');",
        );
    }

    #[test]
    fn rewrites_both_sides_of_a_logical_operator() {
        check(
            r"<?php $any = strpos($a, 'x') !== false || strpos($b, 'y') !== false;",
            r"<?php $any = str_contains($a, 'x') || str_contains($b, 'y');",
        );
    }

    #[test]
    fn rewrites_a_not_identical_strstr_comparison() {
        check(
            r"<?php $isMatch = strstr($haystack, $needle) !== false;",
            r"<?php $isMatch = str_contains($haystack, $needle);",
        );
    }

    #[test]
    fn rewrites_an_identical_strstr_comparison_to_a_negation() {
        check(
            r"<?php $isMatch = strstr($haystack, $needle) === false;",
            r"<?php $isMatch = !str_contains($haystack, $needle);",
        );
    }

    #[test]
    fn drops_a_literal_zero_offset() {
        check(
            r"<?php $isMatch = strpos($haystack, 'a', 0) !== false;",
            r"<?php $isMatch = str_contains($haystack, 'a');",
        );
    }

    #[test]
    fn drops_the_before_needle_flag_of_strstr() {
        check(
            r"<?php $isMatch = strstr($haystack, 'a', true) !== false;",
            r"<?php $isMatch = str_contains($haystack, 'a');",
        );
    }

    #[test]
    fn rewrites_a_loose_strstr_comparison_with_a_literal_needle() {
        check(
            r"<?php $isMatch = strstr($haystack, 'a') != false;",
            r"<?php $isMatch = str_contains($haystack, 'a');",
        );
    }

    #[test]
    fn rewrites_a_loose_equal_strstr_comparison_to_a_negation() {
        check(
            r"<?php $isMatch = false == strstr($haystack, 'a');",
            r"<?php $isMatch = !str_contains($haystack, 'a');",
        );
    }

    #[test]
    fn rewrites_a_loose_strstr_comparison_with_a_variable_needle() {
        check(
            r"<?php $isMatch = strstr($haystack, $needle) == false;",
            r"<?php $isMatch = !str_contains($haystack, $needle);",
        );
    }

    #[test]
    fn rewrites_a_loose_strstr_comparison_with_a_zero_needle() {
        check(
            r"<?php $isMatch = strstr($haystack, '0') == false;",
            r"<?php $isMatch = !str_contains($haystack, '0');",
        );
    }

    #[test]
    fn rewrites_a_loose_strstr_comparison_with_a_before_needle_flag() {
        check(
            r"<?php $isMatch = strstr($haystack, 'a', true) != false;",
            r"<?php $isMatch = str_contains($haystack, 'a');",
        );
    }

    #[test]
    fn leaves_an_empty_string_needle_strstr_untouched() {
        let source = r"<?php $isMatch = strstr($haystack, '') !== false;";
        check(source, source);
    }

    #[test]
    fn drops_an_offset_variable_only_ever_set_to_zero() {
        check(
            r"<?php function run($haystack) { $offset = 0; return strpos($haystack, 'a', $offset) !== false; }",
            r"<?php function run($haystack) { $offset = 0; return str_contains($haystack, 'a'); }",
        );
    }

    #[test]
    fn leaves_an_offset_variable_set_to_another_value() {
        let source =
            r"<?php function run($haystack) { $offset = 1; return strpos($haystack, 'a', $offset) !== false; }";
        check(source, source);
    }

    #[test]
    fn leaves_an_offset_variable_reassigned_in_a_loop() {
        let source = r"<?php function run($haystack) { $offset = 0; while (strpos($haystack, 'a', $offset) !== false) { $offset = 2; } }";
        check(source, source);
    }

    #[test]
    fn leaves_an_offset_parameter() {
        let source = r"<?php function run($haystack, $offset) { $offset = 0; return strpos($haystack, 'a', $offset) !== false; }";
        check(source, source);
    }

    #[test]
    fn leaves_an_offset_variable_a_nested_assignment_sets() {
        let source = r"<?php function run($haystack, $flag) { if ($flag) { $offset = 0; } return strpos($haystack, 'a', $offset) !== false; }";
        check(source, source);
    }

    #[test]
    fn leaves_an_offset_variable_read_before_its_assignment() {
        let source =
            r"<?php function run($haystack) { $found = strpos($haystack, 'a', $offset) !== false; $offset = 0; }";
        check(source, source);
    }

    #[test]
    fn leaves_an_offset_variable_in_a_scope_with_hidden_access() {
        let source = r"<?php function run($haystack) { $offset = 0; extract($_GET); return strpos($haystack, 'a', $offset) !== false; }";
        check(source, source);
    }

    #[test]
    fn leaves_an_offset_variable_read_inside_a_closure() {
        let source = r"<?php function run($haystack) { $offset = 0; return function () use ($haystack) { return strpos($haystack, 'a', $offset) !== false; }; }";
        check(source, source);
    }

    #[test]
    fn leaves_an_offset_variable_outside_a_function() {
        let source = r"<?php $offset = 0; $found = strpos($haystack, 'a', $offset) !== false;";
        check(source, source);
    }

    #[test]
    fn leaves_a_variable_offset_untouched() {
        let source = r"<?php $isMatch = strpos($haystack, 'a', $offset) !== false;";
        check(source, source);
    }

    #[test]
    fn leaves_a_call_with_an_offset_untouched() {
        let source = r"<?php if (strpos($haystack, 'needle', 2) !== false) {}";
        check(source, source);
    }

    #[test]
    fn leaves_an_empty_string_needle_untouched() {
        let source = r"<?php if (strpos($haystack, '') !== false) {}";
        check(source, source);
    }

    #[test]
    fn leaves_a_truthiness_test_untouched() {
        let source = r"<?php if (strpos($haystack, 'needle')) {}";
        check(source, source);
    }

    #[test]
    fn rewrites_a_loose_strpos_comparison() {
        check(
            r"<?php if (strpos($haystack, 'needle') != false) {}",
            r"<?php if (str_contains($haystack, 'needle')) {}",
        );
    }

    #[test]
    fn leaves_a_comparison_against_a_position_untouched() {
        let source = r"<?php if (strpos($haystack, 'needle') !== 0) {}";
        check(source, source);
    }

    #[test]
    fn leaves_stripos_untouched() {
        let source = r"<?php if (stripos($haystack, 'needle') !== false) {}";
        check(source, source);
    }

    #[test]
    fn leaves_a_namespaced_call_untouched() {
        let source = r"<?php if (Some\strpos($haystack, 'needle') !== false) {}";
        check(source, source);
    }

    #[test]
    fn leaves_a_named_argument_call_untouched() {
        let source = r"<?php if (strpos(haystack: $haystack, needle: 'needle') !== false) {}";
        check(source, source);
    }

    #[test]
    fn leaves_a_spread_argument_call_untouched() {
        let source = r"<?php if (strpos(...$args) !== false) {}";
        check(source, source);
    }

    #[test]
    fn leaves_a_partial_application_placeholder_untouched() {
        let source = r"<?php $found = strpos($haystack, ?) !== false;";
        check(source, source);
    }

    #[test]
    fn skips_old_version() {
        let source = r"<?php if (strpos($haystack, 'needle') !== false) {}";
        assert_rule(&StrposToStrContains::with_version(Version::new(7, 4)), source, source);
    }
}
