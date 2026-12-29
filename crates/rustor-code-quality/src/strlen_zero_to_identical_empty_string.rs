//! Replaces a zero-length check through `strlen()` with a comparison against the empty string:
//! `strlen($value) === 0` becomes `$value === ''`, and `strlen($value) > 0` becomes `$value !== ''`. Unless
//! the value is a non-nullable `string` parameter, it is cast with `(string)` first, as strlen() would
//! coerce it.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use php_parser::ast::{
    Arena, ExprBinaryIdentical, ExprBinaryNotIdentical, ExprCastString, ExprFunctionCall, IntoNode, Node, ScalarString,
};
use php_parser::token::TokenId;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{
    comment_text, inspect, leading_token, replace_with_parent, set_leading_trivia, token_comments,
};
use rustor_base::rule::internal::stringparam::Checker;
use rustor_base::rule::internal::{funccall, precedence, tokens};

/// Replaces `strlen($value) === 0` with `$value === ''`.
#[derive(Default)]
pub struct StrlenZeroToIdenticalEmptyString;

impl Rule for StrlenZeroToIdenticalEmptyString {
    fn name(&self) -> &'static str {
        "strlen-zero-to-identical-empty-string"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        // strlen() call address -> whether its value is a string already
        let mut strings: HashMap<usize, bool> = HashMap::new();
        {
            let tree = &*root;
            let checker = Checker::new(tree);
            inspect(tree, &mut |node| {
                if let Some((call, _)) = strlen_comparison(node)
                    && let Some(value) = strlen_value(call)
                {
                    strings.insert(address(call), checker.is_string(value));
                }
                true
            });
        }
        if strings.is_empty() {
            return false;
        }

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
                let wrap = bracketed.borrow_mut().remove(&slot_address(node));
                let (call, _) = strlen_comparison(node)?;
                let is_string = *strings.get(&address(call))?;
                changed = true;
                let comparison = to_empty_string_comparison(arena, node, is_string)?;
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

fn address(call: &ExprFunctionCall<'_>) -> usize {
    std::ptr::from_ref(call) as usize
}

fn slot_address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node) as usize
}

/// The strlen() call a `strlen(X) === 0`, `0 === strlen(X)`, `strlen(X) > 0` or `0 < strlen(X)` comparison
/// checks, and whether it checks for identity.
fn strlen_comparison<'t, 'a>(node: &'t Node<'a>) -> Option<(&'t ExprFunctionCall<'a>, bool)> {
    match node {
        Node::ExprBinaryIdentical(comparison) => {
            let (left, right) = (comparison.left.as_ref()?, comparison.right.as_ref()?);
            if let Some(call) = strlen_of(left)
                && is_zero(right)
            {
                return Some((call, true));
            }
            if let Some(call) = strlen_of(right)
                && is_zero(left)
            {
                return Some((call, true));
            }
            None
        }
        Node::ExprBinaryGreater(comparison) => {
            let call = strlen_of(comparison.left.as_ref()?)?;
            is_zero(comparison.right.as_ref()?).then_some((call, false))
        }
        Node::ExprBinarySmaller(comparison) => {
            let call = strlen_of(comparison.right.as_ref()?)?;
            is_zero(comparison.left.as_ref()?).then_some((call, false))
        }
        _ => None,
    }
}

fn strlen_of<'t, 'a>(expr: &'t Node<'a>) -> Option<&'t ExprFunctionCall<'a>> {
    funccall::named(expr, "strlen", 1)
}

fn strlen_value<'t, 'a>(call: &'t ExprFunctionCall<'a>) -> Option<&'t Node<'a>> {
    match call.args.as_deref()?.first()? {
        Node::Argument(argument) => argument.expr.as_ref(),
        _ => None,
    }
}

fn is_zero(expr: &Node<'_>) -> bool {
    matches!(expr, Node::ScalarLnumber(number) if text(number.value) == "0")
}

fn can_convert(node: &Node<'_>) -> bool {
    if strlen_comparison(node)
        .and_then(|(call, _)| strlen_value(call))
        .is_none()
    {
        return false;
    }
    // a comment inside the comparison goes with it
    comment_text(node) == token_comments(leading_token(node))
}

fn to_empty_string_comparison<'a>(arena: &'a Arena, node: &mut Node<'a>, is_string: bool) -> Option<Node<'a>> {
    let (_, identical) = strlen_comparison(node)?;
    let trivia = leading_token(node).and_then(|leading| leading.free_floating);
    let (left, right) = match node {
        Node::ExprBinaryIdentical(comparison) => (&mut comparison.left, &mut comparison.right),
        Node::ExprBinaryGreater(comparison) => (&mut comparison.left, &mut comparison.right),
        Node::ExprBinarySmaller(comparison) => (&mut comparison.left, &mut comparison.right),
        _ => return None,
    };
    let call = if left.as_ref().is_some_and(|left| strlen_of(left).is_some()) {
        left
    } else {
        right
    };
    let Some(Node::ExprFunctionCall(call)) = call.as_mut() else {
        return None;
    };
    let mut value = funccall::take_argument_expressions(call).into_iter().next()?;
    if !precedence::binds_tighter(&value, precedence::UNARY) {
        value = precedence::wrap(arena, value);
    }

    let mut left = if is_string {
        value
    } else {
        set_leading_trivia(arena, &mut value, tokens::whitespace(arena, " "));
        ExprCastString {
            cast_tkn: Some(tokens::token(arena, TokenId::T_STRING_CAST, "(string)")),
            expr: Some(value),
            ..Default::default()
        }
        .node(arena)
    };
    set_leading_trivia(arena, &mut left, trivia);

    let operator = |id, value| {
        Some(tokens::with_trivia(
            arena,
            tokens::token(arena, id, value),
            tokens::whitespace(arena, " "),
        ))
    };
    let string_tkn = tokens::with_trivia(
        arena,
        tokens::token(arena, TokenId::T_CONSTANT_ENCAPSED_STRING, "''"),
        tokens::whitespace(arena, " "),
    );
    let empty_string = Some(
        ScalarString {
            string_tkn: Some(string_tkn),
            value: string_tkn.value,
            ..Default::default()
        }
        .node(arena),
    );
    Some(if identical {
        ExprBinaryIdentical {
            left: Some(left),
            op_tkn: operator(TokenId::T_IS_IDENTICAL, "==="),
            right: empty_string,
            ..Default::default()
        }
        .node(arena)
    } else {
        ExprBinaryNotIdentical {
            left: Some(left),
            op_tkn: operator(TokenId::T_IS_NOT_IDENTICAL, "!=="),
            right: empty_string,
            ..Default::default()
        }
        .node(arena)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&StrlenZeroToIdenticalEmptyString, source, expected);
    }

    #[test]
    fn compares_a_string_parameter_directly() {
        check(
            "<?php\nfunction run(string $value) {\n    $empty = strlen($value) === 0;\n    $empty = 0 === strlen($value);\n}",
            "<?php\nfunction run(string $value) {\n    $empty = $value === '';\n    $empty = $value === '';\n}",
        );
    }

    #[test]
    fn casts_an_untyped_value() {
        check(
            "<?php\nfunction run($value) {\n    return strlen($value) === 0;\n}",
            "<?php\nfunction run($value) {\n    return (string) $value === '';\n}",
        );
    }

    #[test]
    fn turns_a_greater_than_check_into() {
        check(
            "<?php\nfunction (string $string, $mixed) {\n    strlen($string) > 0;\n    0 < strlen($mixed);\n};",
            "<?php\nfunction (string $string, $mixed) {\n    $string !== '';\n    (string) $mixed !== '';\n};",
        );
    }

    #[test]
    fn casts_a_string_parameter_defaulting_to_null() {
        check(
            "<?php\nfunction run(string $value = null) {\n    return strlen($value) === 0;\n}",
            "<?php\nfunction run(string $value = null) {\n    return (string) $value === '';\n}",
        );
    }

    #[test]
    fn casts_a_reassigned_string_parameter() {
        check(
            "<?php\nfunction run(string $value) {\n    $value = null;\n    return strlen($value) === 0;\n}",
            "<?php\nfunction run(string $value) {\n    $value = null;\n    return (string) $value === '';\n}",
        );
    }

    #[test]
    fn casts_a_method_call() {
        check(
            "<?php\nreturn strlen($this->name()) === 0;",
            "<?php\nreturn (string) $this->name() === '';",
        );
    }

    #[test]
    fn brackets_the_comparison_under_a_tighter_operator() {
        check(
            "<?php\n$x = strlen($a) > 0 == $b;",
            "<?php\n$x = ((string) $a !== '') == $b;",
        );
    }

    #[test]
    fn keeps_a_negative_check() {
        check(
            "<?php\nfunction (string $string) {\n    strlen($string) < 0;\n    0 > strlen($string);\n};",
            "<?php\nfunction (string $string) {\n    strlen($string) < 0;\n    0 > strlen($string);\n};",
        );
    }

    #[test]
    fn keeps_a_non_zero_length() {
        check(
            "<?php\nreturn strlen($value) === 1;",
            "<?php\nreturn strlen($value) === 1;",
        );
    }

    #[test]
    fn brackets_an_argument_that_would_rebind_under_the_cast() {
        check(
            "<?php\nreturn strlen($a . $b) === 0;",
            "<?php\nreturn (string) ($a . $b) === '';",
        );
        check(
            "<?php\nif (0 === strlen($value = $item->getValue())) {}",
            "<?php\nif ((string) ($value = $item->getValue()) === '') {}",
        );
    }

    #[test]
    fn keeps_a_comment_inside() {
        check(
            "<?php\nreturn strlen(/* name */ $value) === 0;",
            "<?php\nreturn strlen(/* name */ $value) === 0;",
        );
    }
}
