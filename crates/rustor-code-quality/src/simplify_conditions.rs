//! Drops a negation over an equality check by inverting the operator: `!($a !== $b)` becomes `$a === $b`, and a
//! strict comparison of one against `true` or `false` collapses into it: `($a === null) === false` becomes
//! `$a !== null`. The ordering operators are inverted only when both operands are provably int, since
//! `!($a < $b)` and `$a >= $b` differ for NAN and for arrays that cannot be compared.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use php_parser::ast::{
    Arena, ExprBinaryEqual, ExprBinaryGreater, ExprBinaryGreaterOrEqual, ExprBinaryIdentical, ExprBinaryNotEqual,
    ExprBinaryNotIdentical, ExprBinarySmaller, ExprBinarySmallerOrEqual, IntoNode, Node,
};
use php_parser::token::{Token, TokenId};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall::is_constant;
use rustor_base::rule::internal::nativetype::{Kind, LazyResolver, Resolver};
use rustor_base::rule::internal::nodeutil::node_id;
use rustor_base::rule::internal::nodewalk::{self, comment_text, leading_token, set_leading_trivia, token_comments};
use rustor_base::rule::internal::precedence;
use rustor_base::rule::internal::tokens;

/// Simplifies negated and true/false-compared equality checks.
pub struct SimplifyConditions;

impl Rule for SimplifyConditions {
    fn name(&self) -> &'static str {
        "simplify-conditions"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let int_orderings = int_orderings(root, context);
        let arena = context.arena;
        // whether each picked node, by address, needs parentheses in its slot
        let wrapped: RefCell<HashMap<usize, bool>> = RefCell::new(HashMap::new());
        let mut changed = false;
        nodewalk::replace_with_parent(
            root,
            &mut |node, parent| {
                let Some(level) = comparison_level(node, &int_orderings) else {
                    return false;
                };
                wrapped
                    .borrow_mut()
                    .insert(node_id(node), precedence::needs_brackets(parent, level));
                true
            },
            &mut |node| {
                // the rewrite may take the check apart even when it gives up
                changed = true;
                let wrap = *wrapped.borrow().get(&node_id(node))?;
                simplify(arena, node, wrap)
            },
        );
        changed
    }
}

/// The negations, by address, of a bracketed ordering check between two provable ints.
fn int_orderings<'a>(root: &Node<'a>, context: &FileContext<'a>) -> HashSet<usize> {
    let resolver = LazyResolver::cached(root, context);
    let mut found = HashSet::new();
    nodewalk::inspect(root, &mut |node| {
        if let Node::ExprBooleanNot(not) = node
            && let Some(ordering) = bracketed(not.expr.as_ref())
            && is_ordering(ordering)
            && let (Some(left), Some(right)) = operands(ordering)
            && is_int(&resolver, left)
            && is_int(&resolver, right)
        {
            found.insert(node_id(node));
        }
        true
    });
    found
}

/// The precedence level of the check the node simplifies to, or none to leave it.
fn comparison_level(node: &Node<'_>, int_orderings: &HashSet<usize>) -> Option<u8> {
    let level = match node {
        Node::ExprBooleanNot(not) => {
            let check = bracketed(not.expr.as_ref())?;
            if !is_equality(check) && !(is_ordering(check) && int_orderings.contains(&node_id(node))) {
                return None;
            }
            let (left, right) = operands(check);
            if left.is_some_and(is_binary) || right.is_some_and(is_binary) {
                return None;
            }
            precedence::level(check)
        }
        Node::ExprBinaryIdentical(identical) => {
            let (left, right) = (identical.left.as_ref()?, identical.right.as_ref()?);
            let (check, _) = compared_to_bool(left, right).or_else(|| compared_to_bool(right, left))?;
            precedence::level(check)
        }
        _ => return None,
    };
    // the dropped `!`, parentheses and true/false take their comments along
    if comment_text(node) != token_comments(leading_token(node)) {
        return None;
    }
    Some(level)
}

fn simplify<'a>(arena: &'a Arena, node: &mut Node<'a>, wrap: bool) -> Option<Node<'a>> {
    let trivia = leading_token(node)?.free_floating;
    let mut comparison = match node {
        Node::ExprBooleanNot(not) => invert(arena, take_bracketed(not.expr.as_mut()?)?),
        Node::ExprBinaryIdentical(identical) => {
            let (left, right) = (identical.left.as_ref()?, identical.right.as_ref()?);
            let (check_slot, is_false) = if let Some((_, is_false)) = compared_to_bool(left, right) {
                (identical.left.as_mut()?, is_false)
            } else {
                let (_, is_false) = compared_to_bool(right, left)?;
                (identical.right.as_mut()?, is_false)
            };
            let check = take_bracketed(check_slot)?;
            if is_false { invert(arena, check) } else { check }
        }
        _ => return None,
    };
    set_leading_trivia(arena, &mut comparison, trivia);
    if wrap {
        return Some(precedence::wrap(arena, comparison));
    }
    Some(comparison)
}

/// The expression inside `(...)`.
fn bracketed<'t, 'a>(expr: Option<&'t Node<'a>>) -> Option<&'t Node<'a>> {
    match expr? {
        Node::ExprBrackets(brackets) => brackets.expr.as_ref(),
        _ => None,
    }
}

fn take_bracketed<'a>(expr: &mut Node<'a>) -> Option<Node<'a>> {
    match expr {
        Node::ExprBrackets(brackets) => brackets.expr.take(),
        _ => None,
    }
}

fn is_equality(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::ExprBinaryIdentical(_)
            | Node::ExprBinaryNotIdentical(_)
            | Node::ExprBinaryEqual(_)
            | Node::ExprBinaryNotEqual(_)
    )
}

fn is_ordering(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::ExprBinarySmaller(_)
            | Node::ExprBinarySmallerOrEqual(_)
            | Node::ExprBinaryGreater(_)
            | Node::ExprBinaryGreaterOrEqual(_)
    )
}

/// Whether an expression is provably an int, a ternary choosing between two ints included.
fn is_int(resolver: &Resolver<'_, '_>, expr: &Node<'_>) -> bool {
    match expr {
        Node::ExprBrackets(brackets) => brackets.expr.as_ref().is_some_and(|inner| is_int(resolver, inner)),
        Node::ExprTernary(ternary) => {
            ternary
                .if_true
                .as_ref()
                .is_some_and(|if_true| is_int(resolver, if_true))
                && ternary
                    .if_false
                    .as_ref()
                    .is_some_and(|if_false| is_int(resolver, if_false))
        }
        _ => resolver.kind(expr) == Kind::Int,
    }
}

/// Matches `($a === $b) === false`: a bracketed strict check compared to a literal true or false, which it
/// already is as a bool. Returns the check and whether it is compared to false.
fn compared_to_bool<'t, 'a>(candidate: &'t Node<'a>, boolean: &Node<'a>) -> Option<(&'t Node<'a>, bool)> {
    let is_false = is_constant(boolean, "false");
    if !is_false && !is_constant(boolean, "true") {
        return None;
    }
    let check = bracketed(Some(candidate))?;
    matches!(check, Node::ExprBinaryIdentical(_) | Node::ExprBinaryNotIdentical(_)).then_some((check, is_false))
}

/// Whether an operand is itself a binary operation, the nesting Rector leaves alone.
fn is_binary(operand: &Node<'_>) -> bool {
    let level = precedence::level(operand);
    level <= precedence::MULTIPLICATIVE || level == precedence::POW
}

fn operands<'t, 'a>(check: &'t Node<'a>) -> (Option<&'t Node<'a>>, Option<&'t Node<'a>>) {
    match check {
        Node::ExprBinaryIdentical(typed) => (typed.left.as_ref(), typed.right.as_ref()),
        Node::ExprBinaryNotIdentical(typed) => (typed.left.as_ref(), typed.right.as_ref()),
        Node::ExprBinaryEqual(typed) => (typed.left.as_ref(), typed.right.as_ref()),
        Node::ExprBinaryNotEqual(typed) => (typed.left.as_ref(), typed.right.as_ref()),
        Node::ExprBinarySmaller(typed) => (typed.left.as_ref(), typed.right.as_ref()),
        Node::ExprBinarySmallerOrEqual(typed) => (typed.left.as_ref(), typed.right.as_ref()),
        Node::ExprBinaryGreater(typed) => (typed.left.as_ref(), typed.right.as_ref()),
        Node::ExprBinaryGreaterOrEqual(typed) => (typed.left.as_ref(), typed.right.as_ref()),
        _ => (None, None),
    }
}

/// The check with its operator negated, keeping the operands and the operator's surrounding whitespace.
fn invert<'a>(arena: &'a Arena, mut check: Node<'a>) -> Node<'a> {
    match &mut check {
        Node::ExprBinaryIdentical(typed) => ExprBinaryNotIdentical {
            left: typed.left.take(),
            op_tkn: operator(arena, typed.op_tkn, TokenId::T_IS_NOT_IDENTICAL, "!=="),
            right: typed.right.take(),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinaryNotIdentical(typed) => ExprBinaryIdentical {
            left: typed.left.take(),
            op_tkn: operator(arena, typed.op_tkn, TokenId::T_IS_IDENTICAL, "==="),
            right: typed.right.take(),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinaryEqual(typed) => ExprBinaryNotEqual {
            left: typed.left.take(),
            op_tkn: operator(arena, typed.op_tkn, TokenId::T_IS_NOT_EQUAL, "!="),
            right: typed.right.take(),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinaryNotEqual(typed) => ExprBinaryEqual {
            left: typed.left.take(),
            op_tkn: operator(arena, typed.op_tkn, TokenId::T_IS_EQUAL, "=="),
            right: typed.right.take(),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinarySmaller(typed) => ExprBinaryGreaterOrEqual {
            left: typed.left.take(),
            op_tkn: operator(arena, typed.op_tkn, TokenId::T_IS_GREATER_OR_EQUAL, ">="),
            right: typed.right.take(),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinarySmallerOrEqual(typed) => ExprBinaryGreater {
            left: typed.left.take(),
            op_tkn: operator(arena, typed.op_tkn, TokenId::char(b'>'), ">"),
            right: typed.right.take(),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinaryGreater(typed) => ExprBinarySmallerOrEqual {
            left: typed.left.take(),
            op_tkn: operator(arena, typed.op_tkn, TokenId::T_IS_SMALLER_OR_EQUAL, "<="),
            right: typed.right.take(),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinaryGreaterOrEqual(typed) => ExprBinarySmaller {
            left: typed.left.take(),
            op_tkn: operator(arena, typed.op_tkn, TokenId::char(b'<'), "<"),
            right: typed.right.take(),
            ..Default::default()
        }
        .node(arena),
        _ => check,
    }
}

fn operator<'a>(arena: &'a Arena, original: Option<&'a Token<'a>>, id: TokenId, value: &str) -> Option<&'a Token<'a>> {
    let token = tokens::token(arena, id, value);
    Some(tokens::with_trivia(
        arena,
        token,
        original.and_then(|original| original.free_floating),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&SimplifyConditions, source, expected);
    }

    #[test]
    fn inverts_a_negated_not_identical() {
        check("<?php\nif (!($foo !== 'bar')) {}", "<?php\nif ($foo === 'bar') {}");
    }

    #[test]
    fn inverts_a_negated_identical() {
        check("<?php\n$baz = !($foo === 'baz');", "<?php\n$baz = $foo !== 'baz';");
    }

    #[test]
    fn inverts_a_negated_loose_comparison() {
        check("<?php\nif (! ($foo != 'bug')) {}", "<?php\nif ($foo == 'bug') {}");
    }

    #[test]
    fn inverts_the_angle_brackets_spelling() {
        check("<?php\nreturn !($foo <> 1);", "<?php\nreturn $foo == 1;");
    }

    #[test]
    fn collapses_a_check_compared_to_false() {
        check(
            "<?php\nif (($value === null) === false) {}",
            "<?php\nif ($value !== null) {}",
        );
    }

    #[test]
    fn collapses_a_check_compared_to_true() {
        check(
            "<?php\nif (($value === null) === true) {}",
            "<?php\nif ($value === null) {}",
        );
    }

    #[test]
    fn collapses_a_yoda_false_comparison() {
        check(
            "<?php\nif (false === ($value !== null)) {}",
            "<?php\nif ($value === null) {}",
        );
    }

    #[test]
    fn keeps_parentheses_next_to_a_looser_operator() {
        check("<?php\nreturn !($a === $b) == $c;", "<?php\nreturn ($a !== $b) == $c;");
    }

    #[test]
    fn keeps_an_ordering_comparison_unsafe_for_nan() {
        check("<?php\nreturn !($bar > 0);", "<?php\nreturn !($bar > 0);");
    }

    #[test]
    fn inverts_an_ordering_comparison_of_two_ints() {
        check(
            "<?php\nfunction run(int $count)\n{\n    return !($count <= 10) && !(1 < (1 ? 2 : 1));\n}",
            "<?php\nfunction run(int $count)\n{\n    return $count > 10 && 1 >= (1 ? 2 : 1);\n}",
        );
    }

    #[test]
    fn keeps_an_ordering_comparison_of_a_float_which_may_be_nan() {
        check(
            "<?php\nfunction run(float $ratio)\n{\n    return !($ratio < 1);\n}",
            "<?php\nfunction run(float $ratio)\n{\n    return !($ratio < 1);\n}",
        );
    }

    #[test]
    fn keeps_an_ordering_comparison_against_a_ternary_with_an_untyped_branch() {
        check(
            "<?php\nfunction run($value)\n{\n    return !(1 < (true ? 2 : $value));\n}",
            "<?php\nfunction run($value)\n{\n    return !(1 < (true ? 2 : $value));\n}",
        );
    }

    #[test]
    fn keeps_a_nested_binary_operand() {
        check("<?php\nreturn !($a + 1 === $b);", "<?php\nreturn !($a + 1 === $b);");
    }

    #[test]
    fn keeps_a_negated_or() {
        check(
            "<?php\nreturn !($a instanceof A || $a instanceof B);",
            "<?php\nreturn !($a instanceof A || $a instanceof B);",
        );
    }

    #[test]
    fn keeps_two_checks_compared_to_each_other() {
        check(
            "<?php\nreturn ($a !== null) === ($b !== null);",
            "<?php\nreturn ($a !== null) === ($b !== null);",
        );
    }

    #[test]
    fn keeps_a_loose_check_compared_to_false() {
        check(
            "<?php\nreturn ($a == null) === false;",
            "<?php\nreturn ($a == null) === false;",
        );
    }

    #[test]
    fn keeps_a_comment_inside() {
        check(
            "<?php\nreturn !(/* note */ $a === $b);",
            "<?php\nreturn !(/* note */ $a === $b);",
        );
    }
}
