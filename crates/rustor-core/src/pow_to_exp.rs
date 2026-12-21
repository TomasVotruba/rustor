//! Replaces a `pow($base, $exponent)` call with the `**` operator PHP 5.6
//! added. An operand that `**` would bind differently is put in parentheses,
//! and a call sitting where `**` would bind to its neighbour - the base of
//! another `**`, a subscripted or dereferenced call - is left alone.

use std::collections::HashSet;

use php_parser::ast::{Arena, ExprBinaryPow, ExprBrackets, ExprFunctionCall, IntoNode, Node};
use php_parser::token::{Token, TokenId};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nodewalk::{comment_text, leading_token, replace, set_leading_trivia};
use rustor_base::rule::internal::tokens::{self, Trivia};

/// Replaces `pow()` with `**`.
#[derive(Default)]
pub struct PowToExp {
    php_version: Option<Version>,
}

impl PowToExp {
    pub fn new(php_version: Option<Version>) -> Self {
        PowToExp { php_version }
    }
}

impl Rule for PowToExp {
    fn name(&self) -> &'static str {
        "pow-to-exp"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["pow"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(5, 6)))
        {
            return false;
        }
        let arena = context.arena;
        let mut tight_slots = HashSet::new();
        let mut changed = false;
        replace(root, &mut |node| {
            if tight_slots.contains(&address(node)) {
                return None;
            }
            if let Some(operand) = tight_operand(node) {
                tight_slots.insert(address(operand));
            }
            let pow = as_pow(arena, node);
            changed |= pow.is_some();
            pow
        });
        changed
    }
}

/// The child a node binds tighter than `**` does, where a `pow()` call cannot
/// be swapped for `**` without parentheses.
fn tight_operand<'t, 'a>(node: &'t Node<'a>) -> Option<&'t Node<'a>> {
    match node {
        Node::ExprBinaryPow(parent) => parent.left.as_ref(),
        Node::ExprArrayDimFetch(parent) => parent.var.as_ref(),
        Node::ExprPropertyFetch(parent) => parent.var.as_ref(),
        Node::ExprNullsafePropertyFetch(parent) => parent.var.as_ref(),
        Node::ExprMethodCall(parent) => parent.var.as_ref(),
        Node::ExprNullsafeMethodCall(parent) => parent.var.as_ref(),
        Node::ExprStaticCall(parent) => parent.class.as_ref(),
        Node::ExprStaticPropertyFetch(parent) => parent.class.as_ref(),
        Node::ExprClassConstFetch(parent) => parent.class.as_ref(),
        Node::ExprClone(parent) => parent.expr.as_ref(),
        _ => None,
    }
}

/// The `**` expression a two-argument `pow()` call turns into, taking over the
/// call's leading trivia.
fn as_pow<'a>(arena: &'a Arena, node: &mut Node<'a>) -> Option<Node<'a>> {
    let call = funccall::named(node, "pow", 2)?;
    if !is_convertible(call) {
        return None;
    }
    let call_leading = leading_token(node).and_then(|token| token.free_floating);
    let Node::ExprFunctionCall(call) = node else {
        return None;
    };
    let mut pow = build_pow(arena, call);
    set_leading_trivia(arena, &mut pow, call_leading);
    Some(pow)
}

/// Whether the call and every `pow()` passed straight as its argument carry
/// no comment, which the conversion would lose.
fn is_convertible(call: &ExprFunctionCall<'_>) -> bool {
    if has_comment(call.open_parenthesis_tkn)
        || has_comment(call.close_parenthesis_tkn)
        || call
            .separator_tkns
            .iter()
            .flatten()
            .any(|separator| has_comment(Some(separator)))
    {
        return false;
    }
    call.args.iter().flatten().all(|node| {
        let Node::Argument(argument) = node else {
            return false;
        };
        if !comment_text(node).is_empty() {
            return false;
        }
        match argument.expr.as_ref().and_then(|expr| funccall::named(expr, "pow", 2)) {
            Some(nested) => is_convertible(nested),
            None => true,
        }
    })
}

/// Builds `base ** exponent` from a convertible `pow()` call, converting a
/// `pow()` passed straight as an argument first.
fn build_pow<'a>(arena: &'a Arena, call: &mut ExprFunctionCall<'a>) -> Node<'a> {
    let mut operands = call
        .args
        .take()
        .into_iter()
        .flatten()
        .filter_map(|argument| match argument {
            Node::Argument(argument) => argument.expr.take(),
            _ => None,
        });
    let base = operands.next().map(|expr| operand(arena, expr));
    let exponent = operands.next().map(|expr| operand(arena, expr));
    let base = base.map(|base| {
        let bare = is_bare_base(&base);
        place_operand(arena, base, bare, None)
    });
    let exponent = exponent.map(|exponent| {
        let bare = is_bare_exponent(&exponent);
        place_operand(arena, exponent, bare, tokens::whitespace(arena, " "))
    });
    let operator = tokens::with_trivia(
        arena,
        tokens::token(arena, TokenId::T_POW, "**"),
        tokens::whitespace(arena, " "),
    );
    ExprBinaryPow {
        left: base,
        op_tkn: Some(operator),
        right: exponent,
        ..Default::default()
    }
    .node(arena)
}

/// An argument's expression, a nested `pow()` call turned into `**`.
fn operand<'a>(arena: &'a Arena, mut expr: Node<'a>) -> Node<'a> {
    if funccall::named(&expr, "pow", 2).is_none() {
        return expr;
    }
    match &mut expr {
        Node::ExprFunctionCall(call) => build_pow(arena, call),
        _ => expr,
    }
}

/// Whether an expression can stand left of `**` unwrapped: a variable, fetch,
/// call, constant or unsigned literal, or a postfix increment.
fn is_bare_base(expr: &Node<'_>) -> bool {
    matches!(
        expr,
        Node::ExprVariable(_)
            | Node::ExprArrayDimFetch(_)
            | Node::ExprPropertyFetch(_)
            | Node::ExprNullsafePropertyFetch(_)
            | Node::ExprStaticPropertyFetch(_)
            | Node::ExprFunctionCall(_)
            | Node::ExprMethodCall(_)
            | Node::ExprNullsafeMethodCall(_)
            | Node::ExprStaticCall(_)
            | Node::ExprConstFetch(_)
            | Node::ExprClassConstFetch(_)
            | Node::ExprBrackets(_)
            | Node::ScalarLnumber(_)
            | Node::ScalarDnumber(_)
            | Node::ScalarString(_)
            | Node::ScalarMagicConstant(_)
            | Node::ExprPostInc(_)
            | Node::ExprPostDec(_)
    )
}

/// Whether an expression can stand right of `**` unwrapped: anything a base
/// can be, another `**`, or a prefix operator.
fn is_bare_exponent(expr: &Node<'_>) -> bool {
    is_bare_base(expr)
        || matches!(
            expr,
            Node::ExprBinaryPow(_)
                | Node::ExprUnaryMinus(_)
                | Node::ExprUnaryPlus(_)
                | Node::ExprBitwiseNot(_)
                | Node::ExprPreInc(_)
                | Node::ExprPreDec(_)
                | Node::ExprCastInt(_)
                | Node::ExprCastDouble(_)
                | Node::ExprCastString(_)
                | Node::ExprCastBool(_)
        )
}

/// Wraps an operand in parentheses unless it can stand bare, and gives it the
/// leading trivia of its new position.
fn place_operand<'a>(arena: &'a Arena, mut expr: Node<'a>, bare: bool, trivia: Trivia<'a>) -> Node<'a> {
    set_leading_trivia(arena, &mut expr, None);
    if !bare {
        expr = ExprBrackets {
            open_parenthesis_tkn: Some(tokens::char_token(arena, b'(')),
            expr: Some(expr),
            close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
            ..Default::default()
        }
        .node(arena);
    }
    set_leading_trivia(arena, &mut expr, trivia);
    expr
}

fn has_comment(carrier: Option<&Token<'_>>) -> bool {
    carrier
        .and_then(|carrier| carrier.free_floating)
        .unwrap_or_default()
        .iter()
        .any(|item| item.id == TokenId::T_COMMENT || item.id == TokenId::T_DOC_COMMENT)
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&PowToExp::default(), source, expected);
    }

    #[test]
    fn replaces_a_literal_call() {
        check("<?php $result = pow(1, 2);", "<?php $result = 1 ** 2;");
    }

    #[test]
    fn replaces_a_root_qualified_call() {
        check("<?php \\pow($base, $exponent);", "<?php $base ** $exponent;");
    }

    #[test]
    fn keeps_postfix_and_prefix_increments_bare() {
        check("<?php pow($a--, ++$b);", "<?php $a-- ** ++$b;");
    }

    #[test]
    fn wraps_a_negative_base() {
        check("<?php echo pow(-2, 3);", "<?php echo (-2) ** 3;");
    }

    #[test]
    fn keeps_a_negative_exponent_bare() {
        check("<?php echo pow(2, -3);", "<?php echo 2 ** -3;");
    }

    #[test]
    fn wraps_lower_precedence_operands() {
        check("<?php pow(1 + 2, 3 * 4);", "<?php (1 + 2) ** (3 * 4);");
    }

    #[test]
    fn wraps_an_assignment_and_a_ternary() {
        check(
            "<?php echo pow($a = 4, $b ? 3 : 4);",
            "<?php echo ($a = 4) ** ($b ? 3 : 4);",
        );
    }

    #[test]
    fn converts_nested_calls_in_one_pass() {
        check("<?php pow(pow(9, 10), pow(11, 12));", "<?php (9 ** 10) ** 11 ** 12;");
    }

    #[test]
    fn converts_a_call_nested_deeper_in_an_argument() {
        check("<?php pow(1 + pow(2, 3), 2);", "<?php (1 + 2 ** 3) ** 2;");
    }

    #[test]
    fn leaves_a_call_that_is_the_base_of_pow_untouched() {
        let source = "<?php pow(2, 3) ** 2;";
        check(source, source);
    }

    #[test]
    fn leaves_a_subscripted_call_untouched() {
        let source = "<?php pow(2, 3)[0];";
        check(source, source);
    }

    #[test]
    fn leaves_a_namespaced_function_untouched() {
        let source = "<?php \\App\\pow(5, 6);";
        check(source, source);
    }

    #[test]
    fn leaves_a_spread_call_untouched() {
        let source = "<?php pow(...$arguments);";
        check(source, source);
    }

    #[test]
    fn leaves_a_first_class_callable_untouched() {
        let source = "<?php $callable = pow(...);";
        check(source, source);
    }

    #[test]
    fn leaves_a_call_with_a_comment_untouched() {
        let source = "<?php pow(2, /* exponent */ 3);";
        check(source, source);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php $result = pow(1, 2);";
        assert_rule(&PowToExp::new(Some(Version::new(5, 5))), source, source);
    }
}
