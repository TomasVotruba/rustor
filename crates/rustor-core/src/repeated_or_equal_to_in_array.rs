//! Folds `$value === 'a' || $value === 'b' || $value === 'c'` into
//! `in_array($value, ['a', 'b', 'c'], true)`, keeping `==` loose. The subject
//! must be side-effect free, as it is now evaluated once, and each value safe
//! to evaluate up front, as the array no longer short-circuits. Brackets
//! around the chain are dropped, as the call needs none.

use std::collections::HashSet;

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::inarraychain::{self, node_id};
use rustor_base::rule::internal::nodewalk::{self, comment_text, set_leading_trivia, token_comments};

/// Replaces a repeated `||` of equal comparisons with in_array().
#[derive(Default)]
pub struct RepeatedOrEqualToInArray;

impl RepeatedOrEqualToInArray {
    pub fn new() -> Self {
        RepeatedOrEqualToInArray
    }
}

impl Rule for RepeatedOrEqualToInArray {
    fn name(&self) -> &'static str {
        "repeated-or-equal-to-in-array"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let constant_expressions = inarraychain::constant_expressions(root);
        let new_classes = new_classes(root);
        let mut changed = false;
        nodewalk::replace(root, &mut |node| {
            if constant_expressions.contains(&node_id(node)) {
                return None;
            }
            if is_unwrappable(node, &new_classes)
                && let Node::ExprBrackets(brackets) = node
            {
                let leading_trivia = brackets.open_parenthesis_tkn?.free_floating;
                let (mut call, _) = inarraychain::fold(arena, brackets.expr.as_mut()?, join, compare)?;
                set_leading_trivia(arena, &mut call, leading_trivia);
                changed = true;
                return Some(call);
            }
            let (mut call, leading_trivia) = inarraychain::fold(arena, node, join, compare)?;
            set_leading_trivia(arena, &mut call, leading_trivia);
            changed = true;
            Some(call)
        });
        changed
    }
}

/// Brackets outside `new`, with no comment past the opening one.
fn is_unwrappable(node: &Node<'_>, new_classes: &HashSet<usize>) -> bool {
    match node {
        Node::ExprBrackets(brackets) => {
            !new_classes.contains(&node_id(node)) && comment_text(node) == token_comments(brackets.open_parenthesis_tkn)
        }
        _ => false,
    }
}

/// The class expressions of `new`, where `new (...)` needs its brackets.
fn new_classes(root: &Node<'_>) -> HashSet<usize> {
    let mut classes = HashSet::new();
    nodewalk::inspect(root, &mut |node| {
        if let Node::ExprNew(new) = node
            && let Some(class) = new.class.as_ref()
        {
            classes.insert(node_id(class));
        }
        true
    });
    classes
}

fn join<'t, 'a>(
    node: &'t mut Node<'a>,
) -> Result<(&'t mut Option<Node<'a>>, &'t mut Option<Node<'a>>), &'t mut Node<'a>> {
    match node {
        Node::ExprBinaryBooleanOr(disjunction) => Ok((&mut disjunction.left, &mut disjunction.right)),
        other => Err(other),
    }
}

fn compare<'t, 'a>(node: &'t mut Node<'a>) -> Option<(&'t mut Option<Node<'a>>, &'t mut Option<Node<'a>>, bool)> {
    match node {
        Node::ExprBinaryIdentical(comparison) => Some((&mut comparison.left, &mut comparison.right, true)),
        Node::ExprBinaryEqual(comparison) => Some((&mut comparison.left, &mut comparison.right, false)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RepeatedOrEqualToInArray::new(), source, expected);
    }

    #[test]
    fn folds_identical_comparisons_into_a_strict_in_array() {
        check(
            "<?php\nif ($value === 'a' || $value === 'b' || $value === 'c') {}",
            "<?php\nif (in_array($value, ['a', 'b', 'c'], true)) {}",
        );
    }

    #[test]
    fn folds_equal_comparisons_into_a_loose_in_array() {
        check(
            "<?php\nif ($value == 'a' || $value == 'b' || $value == 'c') {}",
            "<?php\nif (in_array($value, ['a', 'b', 'c'])) {}",
        );
    }

    #[test]
    fn folds_a_yoda_null_check_of_several_variables() {
        check(
            "<?php\nreturn null === $first || null === $second || null === $third;",
            "<?php\nreturn in_array(null, [$first, $second, $third], true);",
        );
    }

    #[test]
    fn folds_null_empty_string_and_empty_array_comparisons() {
        check(
            "<?php\nreturn $value === null || $value === '' || $value === [];",
            "<?php\nreturn in_array($value, [null, '', []], true);",
        );
    }

    #[test]
    fn leaves_an_array_value_holding_a_call_untouched() {
        let source = "<?php\nreturn $value === null || $value === '' || $value === [load()];";
        check(source, source);
    }

    #[test]
    fn folds_the_leading_part_of_a_longer_chain() {
        check(
            "<?php\n$is = $value === 1 || $value === 2 || $value === 3 || $other === 4;",
            "<?php\n$is = in_array($value, [1, 2, 3], true) || $other === 4;",
        );
    }

    #[test]
    fn drops_the_brackets_of_a_chain_inside_and() {
        check(
            "<?php\nif (($value === 1 || $value === 2 || $value === 3) && $other) {}",
            "<?php\nif (in_array($value, [1, 2, 3], true) && $other) {}",
        );
    }

    #[test]
    fn drops_the_brackets_of_a_negated_chain() {
        check(
            "<?php\n$is = !($value === 1 || $value === 2 || $value === 3);",
            "<?php\n$is = !in_array($value, [1, 2, 3], true);",
        );
    }

    #[test]
    fn keeps_the_brackets_of_a_chain_that_is_not_folded() {
        check(
            "<?php\n$is = ($value === 1 || $value === 2) && $other;",
            "<?php\n$is = ($value === 1 || $value === 2) && $other;",
        );
    }

    #[test]
    fn keeps_the_brackets_of_a_new_class_expression() {
        check(
            "<?php\n$object = new ($value === 1 || $value === 2 || $value === 3);",
            "<?php\n$object = new (in_array($value, [1, 2, 3], true));",
        );
    }

    #[test]
    fn keeps_two_comparisons() {
        check(
            "<?php\n$is = $value === 'a' || $value === 'b';",
            "<?php\n$is = $value === 'a' || $value === 'b';",
        );
    }

    #[test]
    fn keeps_a_mix_of_equal_and_identical() {
        check(
            "<?php\n$is = $value == 'a' || $value == 'b' || $value === null;",
            "<?php\n$is = $value == 'a' || $value == 'b' || $value === null;",
        );
    }

    #[test]
    fn keeps_different_subjects() {
        check(
            "<?php\n$is = $value === 'a' || $value === 'b' || $other === 'c';",
            "<?php\n$is = $value === 'a' || $value === 'b' || $other === 'c';",
        );
    }

    #[test]
    fn keeps_a_value_the_chain_would_short_circuit_before_calling() {
        check(
            "<?php\n$is = null === $a || null === $b || null === $b->get();",
            "<?php\n$is = null === $a || null === $b || null === $b->get();",
        );
    }

    #[test]
    fn keeps_a_subject_with_a_side_effect() {
        check(
            "<?php\n$is = next($items) === 1 || next($items) === 2 || next($items) === 3;",
            "<?php\n$is = next($items) === 1 || next($items) === 2 || next($items) === 3;",
        );
    }

    #[test]
    fn keeps_a_constant_expression() {
        let source = "<?php\nclass Env {\n    const IS = (ENV === 'a' || ENV === 'b' || ENV === 'c');\n    public function run($flag = ENV === 'a' || ENV === 'b' || ENV === 'c') {}\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_chain_with_a_comment_inside() {
        check(
            "<?php\n$is = $value === 'a' /* first */ || $value === 'b' || $value === 'c';",
            "<?php\n$is = $value === 'a' /* first */ || $value === 'b' || $value === 'c';",
        );
    }
}
