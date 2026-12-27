//! Compares with the strict toBe() matcher instead of `===` - port of Rector's
//! ExpectIdenticalToToBeRector.

use php_parser::ast::{Arena, Argument, ExprMethodCall, ExprPropertyFetch, IntoNode, Node, Vec};
use php_parser::token::TokenId;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::positional_arguments;
use rustor_base::rule::internal::nodeutil::{identifier, identifier_name, move_leading_trivia};
use rustor_base::rule::internal::nodewalk::set_leading_trivia;
use rustor_base::rule::internal::pest::{
    expected_value, expected_value_mut, is_not, rename_method, rewrite_last_matchers,
};
use rustor_base::rule::internal::tokens;

/// Turns `expect($name === 'Tom')->toBeTrue()` into `expect($name)->toBe('Tom')`.
pub struct PestExpectIdenticalToToBe;

impl Rule for PestExpectIdenticalToToBe {
    fn name(&self) -> &'static str {
        "pest-expect-identical-to-to-be"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        rewrite_last_matchers(root, &mut |call| rewrite_matcher(context.arena, call).is_some())
    }
}

fn rewrite_matcher<'a>(arena: &'a Arena, call: &mut ExprMethodCall<'a>) -> Option<()> {
    let name = identifier_name(call.method.as_ref())?;
    let is_true = name.eq_ignore_ascii_case("toBeTrue");
    if !is_true && !name.eq_ignore_ascii_case("toBeFalse") || is_not(call.var.as_ref()?) {
        return None;
    }
    // only the message is allowed
    positional_arguments(call.args.as_deref().unwrap_or_default())?;
    let is_identical = match expected_value(call)? {
        Node::ExprBinaryIdentical(_) => true,
        Node::ExprBinaryNotIdentical(_) => false,
        _ => return None,
    };

    let comparison = expected_value_mut(call)?;
    let (left, right) = match comparison {
        Node::ExprBinaryIdentical(binary) => (binary.left.take()?, binary.right.take()?),
        Node::ExprBinaryNotIdentical(binary) => (binary.left.take()?, binary.right.take()?),
        _ => return None,
    };
    let (actual, mut expected) = if is_literal(&left) {
        let mut actual = right;
        move_leading_trivia(arena, &left, &mut actual);
        (actual, left)
    } else {
        (left, right)
    };
    *comparison = actual;

    if is_identical != is_true {
        negate(arena, call);
    }
    rename_method(arena, call, "toBe");
    prepend_argument(arena, call, &mut expected);
    call.args.as_mut()?.insert(
        0,
        Argument {
            expr: Some(expected),
            ..Default::default()
        }
        .node(arena),
    );
    Some(())
}

fn is_literal(expr: &Node<'_>) -> bool {
    matches!(
        expr,
        Node::ScalarString(_) | Node::ScalarLnumber(_) | Node::ScalarDnumber(_) | Node::ExprConstFetch(_)
    )
}

/// Puts `->not` before the matcher.
fn negate<'a>(arena: &'a Arena, call: &mut ExprMethodCall<'a>) {
    let not = ExprPropertyFetch {
        var: call.var.take(),
        object_operator_tkn: call.object_operator_tkn,
        prop: Some(identifier(arena, TokenId::T_STRING, "not")),
        ..Default::default()
    };
    call.var = Some(not.node(arena));
    call.object_operator_tkn = Some(tokens::token(arena, TokenId::T_OBJECT_OPERATOR, "->"));
}

/// Makes room for a first argument: it takes the whitespace of the message, which moves behind a comma.
fn prepend_argument<'a>(arena: &'a Arena, call: &mut ExprMethodCall<'a>, argument: &mut Node<'a>) {
    set_leading_trivia(arena, argument, None);
    let arguments = call.args.get_or_insert_with(|| Vec::new_in(arena));
    let Some(message) = arguments.first_mut() else {
        return;
    };
    move_leading_trivia(arena, message, argument);
    set_leading_trivia(arena, message, tokens::whitespace(arena, " "));
    call.separator_tkns
        .get_or_insert_with(|| Vec::new_in(arena))
        .insert(0, tokens::char_token(arena, b','));
}

#[cfg(test)]
mod tests {
    use super::PestExpectIdenticalToToBe;
    use rustor_base::testing::assert_rule;

    #[test]
    fn compares_with_the_matcher() {
        assert_rule(
            &PestExpectIdenticalToToBe,
            "<?php
expect($name === 'Tom')->toBeTrue();
expect($name !== 'Tom')->toBeTrue('some message');
expect($name === $other)->toBeFalse();
expect($name !== $other)->toBeFalse();",
            "<?php
expect($name)->toBe('Tom');
expect($name)->not->toBe('Tom', 'some message');
expect($name)->not->toBe($other);
expect($name)->toBe($other);",
        );
    }

    #[test]
    fn expects_the_literal_of_a_yoda_comparison() {
        assert_rule(
            &PestExpectIdenticalToToBe,
            "<?php
expect('Tom' === $name)->toBeTrue();
expect(null !== $name)->toBeTrue();",
            "<?php
expect($name)->toBe('Tom');
expect($name)->not->toBe(null);",
        );
    }

    #[test]
    fn rewrites_each_value_of_a_chain() {
        assert_rule(
            &PestExpectIdenticalToToBe,
            "<?php
expect($a === $b)->toBeTrue()
    ->and($c !== $d)->toBeTrue();
expect($a !== $b)
    ->toBeTrue();",
            "<?php
expect($a)->toBe($b)
    ->and($c)->not->toBe($d);
expect($a)
    ->not->toBe($b);",
        );
    }

    #[test]
    fn leaves_other_comparisons_untouched() {
        let source = "<?php
expect($name === null || $name === 'Tom')->toBeTrue();
expect($name == 'Tom')->toBeTrue();
expect($name === 'Tom')->not->toBeTrue();
expect($name === 'Tom')->toBeTrue()->toBeBool();
$matcher->and($name === 'Tom')->toBeTrue();";
        assert_rule(&PestExpectIdenticalToToBe, source, source);
    }
}
