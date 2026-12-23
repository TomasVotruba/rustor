//! Replaces `in_array()` over a one-item array literal with a direct comparison: `in_array($type, ['a'],
//! true)` becomes `$type === 'a'`, the loose form `==`, and a negated call `!==`/`!=`. Only a literal
//! `true`/`false` strict flag is read; any other third argument is left alone, as are operands that would
//! rebind next to the comparison.

use std::cell::RefCell;
use std::collections::HashSet;

use php_parser::ast::{
    Arena, ExprBinaryEqual, ExprBinaryIdentical, ExprBinaryNotEqual, ExprBinaryNotIdentical, ExprFunctionCall,
    IntoNode, Node,
};
use php_parser::token::TokenId;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{
    comment_text, leading_token, replace_with_parent, set_leading_trivia, token_comments,
};
use rustor_base::rule::internal::{funccall, precedence, tokens};

/// Replaces `in_array($needle, [$value])` with `$needle == $value`.
#[derive(Default)]
pub struct SingleInArrayToCompare;

impl Rule for SingleInArrayToCompare {
    fn name(&self) -> &'static str {
        "single-in-array-to-compare"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        // slots whose comparison needs brackets under their parent
        let bracketed: RefCell<HashSet<usize>> = RefCell::new(HashSet::new());
        let mut changed = false;
        replace_with_parent(
            root,
            &mut |node, parent| {
                if !can_convert(node) {
                    return false;
                }
                if precedence::needs_brackets(parent, precedence::EQUALITY) {
                    bracketed.borrow_mut().insert(slot_address(node));
                }
                true
            },
            &mut |node| {
                // the rewrite may take the call apart even when it gives up
                changed = true;
                let wrap = bracketed.borrow_mut().remove(&slot_address(node));
                let comparison = to_comparison(arena, node)?;
                Some(if wrap {
                    precedence::wrap(arena, comparison)
                } else {
                    comparison
                })
            },
        );
        changed
    }
}

fn slot_address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node) as usize
}

/// The call under an optional `!`, and whether it is negated.
fn unnegated<'t, 'a>(node: &'t Node<'a>) -> Option<(&'t Node<'a>, bool)> {
    match node {
        Node::ExprBooleanNot(boolean_not) => Some((boolean_not.expr.as_ref()?, true)),
        _ => Some((node, false)),
    }
}

fn can_convert(node: &Node<'_>) -> bool {
    let Some((call, _)) = unnegated(node) else {
        return false;
    };
    if match_single_in_array(call).is_none() {
        return false;
    }
    // a comment inside the call goes with it
    comment_text(node) == token_comments(leading_token(node))
}

/// Matches `in_array($needle, [$value])` with an optional literal strict flag, returning whether it is
/// strict.
fn match_single_in_array(node: &Node<'_>) -> Option<bool> {
    let mut strict = false;
    let call = match funccall::named(node, "in_array", 2) {
        Some(call) => call,
        None => {
            let call = with_strict_flag(node)?;
            let flag = argument(call.args.as_deref()?, 2)?;
            if funccall::is_constant(flag, "true") {
                strict = true;
            } else if !funccall::is_constant(flag, "false") {
                return None;
            }
            call
        }
    };
    let arguments = call.args.as_deref()?;
    let Node::ExprArray(haystack) = argument(arguments, 1)? else {
        return None;
    };
    let Some([Node::ExprArrayItem(item)]) = haystack.items.as_deref() else {
        return None;
    };
    let value = item.val.as_ref()?;
    if item.ellipsis_tkn.is_some() || item.ampersand_tkn.is_some() || item.key.is_some() {
        return None;
    }
    let needle = argument(arguments, 0)?;
    if !precedence::binds_tighter(needle, precedence::EQUALITY)
        || !precedence::binds_tighter(value, precedence::EQUALITY)
    {
        return None;
    }
    Some(strict)
}

/// The `in_array()` call with a third argument, plain or named `strict:`.
fn with_strict_flag<'t, 'a>(node: &'t Node<'a>) -> Option<&'t ExprFunctionCall<'a>> {
    if let Some(call) = funccall::named(node, "in_array", 3) {
        return Some(call);
    }
    let Node::ExprFunctionCall(call) = node else {
        return None;
    };
    let part = funccall::single_name_part(call.function.as_ref())?;
    let [Node::Argument(needle), Node::Argument(haystack), Node::Argument(flag)] = call.args.as_deref()? else {
        return None;
    };
    let is_plain = [needle, haystack, flag]
        .iter()
        .all(|argument| argument.variadic_tkn.is_none())
        && needle.name.is_none()
        && haystack.name.is_none()
        && identifier_name(flag.name.as_ref()) == Some("strict");
    (text(part.value).eq_ignore_ascii_case("in_array") && is_plain).then_some(call)
}

fn argument<'t, 'a>(arguments: &'t [Node<'a>], index: usize) -> Option<&'t Node<'a>> {
    match arguments.get(index)? {
        Node::Argument(argument) => argument.expr.as_ref(),
        _ => None,
    }
}

fn to_comparison<'a>(arena: &'a Arena, node: &mut Node<'a>) -> Option<Node<'a>> {
    let (call, negated) = unnegated(node)?;
    let strict = match_single_in_array(call)?;
    let trivia = leading_token(node).and_then(|leading| leading.free_floating);
    let call = match node {
        Node::ExprBooleanNot(boolean_not) => boolean_not.expr.as_mut()?,
        call => call,
    };
    let Node::ExprFunctionCall(call) = call else {
        return None;
    };
    let mut arguments = funccall::take_argument_expressions(call).into_iter();
    let mut needle = arguments.next()?;
    let Node::ExprArray(haystack) = arguments.next()? else {
        return None;
    };
    let Node::ExprArrayItem(item) = haystack.items.as_mut()?.first_mut()? else {
        return None;
    };
    let mut value = item.val.take()?;

    set_leading_trivia(arena, &mut needle, trivia);
    set_leading_trivia(arena, &mut value, tokens::whitespace(arena, " "));
    Some(build_comparison(arena, needle, value, strict, negated))
}

fn build_comparison<'a>(arena: &'a Arena, left: Node<'a>, right: Node<'a>, strict: bool, negated: bool) -> Node<'a> {
    let operator = |id, value| {
        Some(tokens::with_trivia(
            arena,
            tokens::token(arena, id, value),
            tokens::whitespace(arena, " "),
        ))
    };
    let (left, right) = (Some(left), Some(right));
    match (strict, negated) {
        (true, true) => ExprBinaryNotIdentical {
            left,
            op_tkn: operator(TokenId::T_IS_NOT_IDENTICAL, "!=="),
            right,
            ..Default::default()
        }
        .node(arena),
        (true, false) => ExprBinaryIdentical {
            left,
            op_tkn: operator(TokenId::T_IS_IDENTICAL, "==="),
            right,
            ..Default::default()
        }
        .node(arena),
        (false, true) => ExprBinaryNotEqual {
            left,
            op_tkn: operator(TokenId::T_IS_NOT_EQUAL, "!="),
            right,
            ..Default::default()
        }
        .node(arena),
        (false, false) => ExprBinaryEqual {
            left,
            op_tkn: operator(TokenId::T_IS_EQUAL, "=="),
            right,
            ..Default::default()
        }
        .node(arena),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&SingleInArrayToCompare, source, expected);
    }

    #[test]
    fn compares_strictly() {
        check(
            "<?php\n$isIt = in_array(strtolower($type), ['$this'], true);",
            "<?php\n$isIt = strtolower($type) === '$this';",
        );
    }

    #[test]
    fn compares_loosely() {
        check(
            "<?php\n$isIt = in_array(strtolower($type), ['$this']);",
            "<?php\n$isIt = strtolower($type) == '$this';",
        );
    }

    #[test]
    fn compares_loosely_with_a_false_flag() {
        check(
            "<?php\n$isIt = in_array($type, ['a'], false);",
            "<?php\n$isIt = $type == 'a';",
        );
    }

    #[test]
    fn negates_a_strict_comparison() {
        check(
            "<?php\n$isIt = ! in_array(strtolower($type), ['$this'], true);",
            "<?php\n$isIt = strtolower($type) !== '$this';",
        );
    }

    #[test]
    fn negates_a_loose_comparison() {
        check(
            "<?php\n$isIt = !in_array($type, ['$this']);",
            "<?php\n$isIt = $type != '$this';",
        );
    }

    #[test]
    fn keeps_a_condition_unbracketed() {
        check(
            "<?php\nif (in_array($type, ['a'], true) && $b) {}",
            "<?php\nif ($type === 'a' && $b) {}",
        );
    }

    #[test]
    fn brackets_the_comparison_under_a_tighter_operator() {
        check(
            "<?php\n$x = in_array($type, ['a']) . 'b';",
            "<?php\n$x = ($type == 'a') . 'b';",
        );
    }

    #[test]
    fn keeps_more_items() {
        check(
            "<?php\n$isIt = in_array($type, ['$this', 'two']);",
            "<?php\n$isIt = in_array($type, ['$this', 'two']);",
        );
    }

    #[test]
    fn keeps_an_unpacked_item() {
        check(
            "<?php\necho in_array('a', [...$a]);",
            "<?php\necho in_array('a', [...$a]);",
        );
    }

    #[test]
    fn keeps_a_non_literal_strict_flag() {
        check(
            "<?php\necho in_array('a', ['b'], $strict);",
            "<?php\necho in_array('a', ['b'], $strict);",
        );
    }

    #[test]
    fn keeps_a_needle_that_would_rebind() {
        check(
            "<?php\necho in_array($a ?? $b, ['b']);",
            "<?php\necho in_array($a ?? $b, ['b']);",
        );
    }

    #[test]
    fn keeps_a_comment_inside() {
        check(
            "<?php\necho in_array($a, [/* only */ 'b']);",
            "<?php\necho in_array($a, [/* only */ 'b']);",
        );
    }

    #[test]
    fn reads_a_named_strict_flag() {
        assert_rule(
            &SingleInArrayToCompare,
            "<?php\n$a = ! in_array($value, [1], strict: false);\n$b = in_array($value, [1], strict: true);",
            "<?php\n$a = $value != 1;\n$b = $value === 1;",
        );
    }

    #[test]
    fn keeps_a_dynamic_strict_flag() {
        let source = "<?php\n$a = in_array('1', [1], $strict);\n$b = in_array('1', [1], strict: $strict);\n$c = in_array('1', [1], ...$options);";
        assert_rule(&SingleInArrayToCompare, source, source);
    }
}
