//! Replaces a ternary yielding its own condition, such as `$flag ? true : false`
//! over a bool or `$items ?: []` over an array, with the condition.

use php_parser::ast::{ExprTernary, Node};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::boolexpr;
use rustor_base::rule::internal::flow::Atom;
use rustor_base::rule::internal::nativetype::is_int_literal;
use rustor_base::rule::internal::nodewalk::{comment_text, inspect, replace, token_comments, token_text};
use rustor_base::rule::internal::sideeffect;
use rustor_base::rule::internal::types::Types;

/// Removes ternaries that yield their own condition.
pub struct RemoveUselessTernary;

impl Rule for RemoveUselessTernary {
    fn name(&self) -> &'static str {
        "remove-useless-ternary"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut useless = std::collections::HashSet::new();
        {
            let types = context.file_object_types(root);
            inspect(root, &mut |node| {
                if let Node::ExprTernary(ternary) = node
                    && is_useless(ternary, &types)
                    && !has_comment(ternary)
                {
                    useless.insert(&**ternary as *const ExprTernary<'_> as usize);
                }
                true
            });
        }
        if useless.is_empty() {
            return false;
        }
        replace(root, &mut |node| {
            let Node::ExprTernary(ternary) = node else {
                return None;
            };
            if !useless.contains(&(&**ternary as *const ExprTernary<'_> as usize)) {
                return None;
            }
            ternary.cond.take()
        });
        true
    }
}

fn is_useless(ternary: &ExprTernary<'_>, types: &Types<'_>) -> bool {
    let Some(condition) = ternary.cond.as_ref() else {
        return false;
    };
    let Some(if_false) = ternary.if_false.as_ref() else {
        return false;
    };
    if matches!(condition, Node::ExprBooleanNot(_)) {
        return false;
    }
    let Some(known) = types.bound(condition) else {
        return false;
    };
    if known.is_bool() && ternary.if_true.as_ref().is_some_and(boolexpr::is_true) && boolexpr::is_false(if_false) {
        return true;
    }
    if let Some(if_true) = ternary.if_true.as_ref() {
        // the condition is evaluated twice when it holds, once after the rewrite
        if token_text(if_true) != token_text(condition) || !sideeffect::pure(Some(condition)) {
            return false;
        }
    }
    if known.is_bool() {
        boolexpr::is_false(if_false)
    } else if known.is(&Atom::ARRAY) {
        matches!(if_false, Node::ExprArray(array) if array.items.as_ref().is_none_or(|items| items.is_empty()))
    } else {
        known.is_int() && is_int_literal(if_false, "0")
    }
}

/// Whether dropping everything but the condition would lose a comment.
fn has_comment(ternary: &ExprTernary<'_>) -> bool {
    !token_comments(ternary.question_tkn).is_empty()
        || !token_comments(ternary.colon_tkn).is_empty()
        || ternary
            .if_true
            .as_ref()
            .is_some_and(|if_true| !comment_text(if_true).is_empty())
        || ternary
            .if_false
            .as_ref()
            .is_some_and(|if_false| !comment_text(if_false).is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn drops_a_ternary_over_a_bool_array_or_int_parameter() {
        assert_rule(
            &RemoveUselessTernary,
            "<?php
function run(bool $flag, array $items, int $count)
{
    $a = $flag ? true : false;
    $b = $flag ?: false;
    $c = $items ?: [];
    $d = $count ?: 0;
    $e = $flag ? $flag : false;
}",
            "<?php
function run(bool $flag, array $items, int $count)
{
    $a = $flag;
    $b = $flag;
    $c = $items;
    $d = $count;
    $e = $flag;
}",
        );
    }

    #[test]
    fn drops_a_ternary_over_a_comparison() {
        assert_rule(
            &RemoveUselessTernary,
            "<?php\n$result = $left === $right ? true : false;",
            "<?php\n$result = $left === $right;",
        );
    }

    #[test]
    fn keeps_a_ternary_over_an_untyped_or_retyped_value() {
        let source = "<?php
function run($flag, int $count, bool $other)
{
    $a = $flag ?: false;
    $count = 'text';
    $b = $count ?: 0;
    $c = !$other ? true : false;
    $d = $other ? true : null;
}";
        assert_rule(&RemoveUselessTernary, source, source);
    }

    #[test]
    fn keeps_a_ternary_whose_branches_carry_a_comment() {
        let source = "<?php
function run(bool $flag)
{
    return $flag ? true : /* never */ false;
}";
        assert_rule(&RemoveUselessTernary, source, source);
    }
}
