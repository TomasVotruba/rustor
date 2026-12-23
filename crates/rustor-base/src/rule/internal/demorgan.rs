//! Pushes a `!` into a bracketed `||` or `&&` of two operands, flipping the
//! operator and negating each side: `!($a || $b)` becomes `!$a && !$b`.
//! An ordering comparison flips only when both operands are proven int.
//! A condition that would only gain negations is left alone.

use std::cell::RefCell;
use std::collections::HashSet;

use php_parser::ast::{
    Arena, ExprBinaryBooleanAnd, ExprBinaryBooleanOr, ExprBinaryGreater, ExprBinaryGreaterOrEqual, ExprBinarySmaller,
    ExprBinarySmallerOrEqual, IntoNode, Node,
};
use php_parser::token::{Token, TokenId};

use super::boolexpr;
use super::nativetype::{Kind, LazyResolver};
use super::nodeutil::node_id;
use super::nodewalk;
use super::precedence;
use super::tokens;
use crate::rector::FileContext;

/// Rewrites every negated `||` (or `&&`, when from_and is set) of two operands
/// that sits where its unbracketed replacement parses the same.
pub fn apply<'a>(context: &FileContext<'a>, root: &mut Node<'a>, from_and: bool) {
    let arena = context.arena;
    let int_orderings = int_orderings(root, context);
    // brackets are added where Rector prints them, around a nested `||` and on the right of the same operator
    let bracketed = RefCell::new(HashSet::new());
    nodewalk::replace_with_parent(
        root,
        &mut |child, parent| match slot_needs_brackets(child, parent, from_and) {
            Some(needs_brackets) => {
                let candidate = is_candidate(child, from_and, &int_orderings);
                if candidate && needs_brackets {
                    bracketed.borrow_mut().insert(node_id(child));
                }
                candidate
            }
            None => false,
        },
        &mut |child| {
            let in_brackets = bracketed.borrow_mut().remove(&node_id(child));
            let inverted = invert_negated(arena, child, from_and, &int_orderings)?;
            Some(if in_brackets {
                nodewalk::bracketed(arena, inverted)
            } else {
                inverted
            })
        },
    );
}

/// Whether the child sits in a rewritten slot of the parent, and if so whether
/// its replacement, an `||` when from_and is set and an `&&` otherwise, needs brackets there.
fn slot_needs_brackets(child: &Node<'_>, parent: &Node<'_>, from_and: bool) -> Option<bool> {
    let is = |slot: &Option<Node<'_>>| slot.as_ref().is_some_and(|slot| node_id(slot) == node_id(child));
    match parent {
        Node::ExprAssign(node) => is(&node.expr).then_some(false),
        Node::StmtReturn(node) => is(&node.expr).then_some(false),
        Node::StmtIf(node) => is(&node.cond).then_some(false),
        Node::StmtElseIf(node) => is(&node.cond).then_some(false),
        Node::StmtWhile(node) => is(&node.cond).then_some(false),
        Node::StmtDo(node) => is(&node.cond).then_some(false),
        Node::Argument(node) => is(&node.expr).then_some(false),
        Node::ExprArrayItem(node) => is(&node.val).then_some(false),
        Node::ExprArrowFunction(node) => is(&node.expr).then_some(false),
        Node::ExprBrackets(node) => is(&node.expr).then_some(false),
        Node::ExprTernary(node) => (is(&node.cond) || is(&node.if_true) || is(&node.if_false)).then_some(false),
        Node::ExprBinaryBooleanOr(node) if is(&node.right) => Some(from_and),
        Node::ExprBinaryBooleanOr(node) => is(&node.left).then_some(false),
        Node::ExprBinaryBooleanAnd(node) if is(&node.right) => Some(true),
        Node::ExprBinaryBooleanAnd(node) => is(&node.left).then_some(from_and),
        Node::ExprBinaryLogicalAnd(node) => (is(&node.left) || is(&node.right)).then_some(false),
        Node::ExprBinaryLogicalOr(node) => (is(&node.left) || is(&node.right)).then_some(false),
        _ => None,
    }
}

/// The two operands of the negated bracketed operator a rewrite applies to.
fn operands<'t, 'a>(node: &'t Node<'a>, from_and: bool) -> Option<(&'t Node<'a>, &'t Node<'a>)> {
    let Node::ExprBooleanNot(negation) = node else {
        return None;
    };
    let Some(Node::ExprBrackets(brackets)) = negation.expr.as_ref() else {
        return None;
    };
    match (brackets.expr.as_ref()?, from_and) {
        (Node::ExprBinaryBooleanAnd(and), true) => Some((and.left.as_ref()?, and.right.as_ref()?)),
        (Node::ExprBinaryBooleanOr(or), false) => Some((or.left.as_ref()?, or.right.as_ref()?)),
        _ => None,
    }
}

fn is_candidate(node: &Node<'_>, from_and: bool, int_orderings: &HashSet<usize>) -> bool {
    let Some((left, right)) = operands(node, from_and) else {
        return false;
    };
    let Node::ExprBooleanNot(negation) = node else {
        return false;
    };
    // a comment inside would be dropped with the brackets
    if nodewalk::comment_text(node) != nodewalk::token_comments(negation.exclamation_tkn) {
        return false;
    }
    // a longer chain is left alone, as Rector does
    !is_logical(left)
        && !is_logical(right)
        && invertible(left)
        && invertible(right)
        && is_readable_inverse(left, right, int_orderings)
}

/// Whether at least one operand inverts without a new `!`, and none ends up as `!(...)`.
fn is_readable_inverse(left: &Node<'_>, right: &Node<'_>, int_orderings: &HashSet<usize>) -> bool {
    match (
        inverts_cleanly(left, int_orderings),
        inverts_cleanly(right, int_orderings),
    ) {
        (true, true) => true,
        (true, false) => !needs_brackets_on_negation(right),
        (false, true) => !needs_brackets_on_negation(left),
        (false, false) => false,
    }
}

/// Whether an operand drops its `!` or flips its comparison operator.
fn inverts_cleanly(node: &Node<'_>, int_orderings: &HashSet<usize>) -> bool {
    match node {
        Node::ExprBooleanNot(_) => true,
        Node::ExprBrackets(brackets) => brackets.expr.as_ref().is_some_and(is_equality),
        _ => is_equality(node) || int_orderings.contains(&node_id(node)),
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

/// Whether an operand that does not invert cleanly is negated as `!(...)`.
fn needs_brackets_on_negation(node: &Node<'_>) -> bool {
    let level = precedence::level(node);
    matches!(node, Node::ExprBrackets(_)) || level < precedence::BOOLEAN_NOT || level == precedence::POW
}

fn invert_negated<'a>(
    arena: &'a Arena,
    node: &mut Node<'a>,
    from_and: bool,
    int_orderings: &HashSet<usize>,
) -> Option<Node<'a>> {
    let Node::ExprBooleanNot(negation) = node else {
        return None;
    };
    let exclamation_trivia = negation
        .exclamation_tkn
        .and_then(|exclamation| exclamation.free_floating);
    let Some(Node::ExprBrackets(brackets)) = negation.expr.as_mut() else {
        return None;
    };
    let (left, right) = match brackets.expr.as_mut()? {
        Node::ExprBinaryBooleanAnd(and) => (and.left.take()?, and.right.take()?),
        Node::ExprBinaryBooleanOr(or) => (or.left.take()?, or.right.take()?),
        _ => return None,
    };

    let mut inverted_left = invert(arena, left, int_orderings);
    let mut inverted_right = invert(arena, right, int_orderings);
    nodewalk::set_leading_trivia(arena, &mut inverted_left, exclamation_trivia);

    let operator_trivia = tokens::whitespace(arena, " ");
    nodewalk::set_leading_trivia(arena, &mut inverted_right, operator_trivia);
    if from_and {
        let token = tokens::token(arena, TokenId::T_BOOLEAN_OR, "||");
        return Some(
            ExprBinaryBooleanOr {
                left: Some(inverted_left),
                op_tkn: Some(tokens::with_trivia(arena, token, operator_trivia)),
                right: Some(inverted_right),
                ..Default::default()
            }
            .node(arena),
        );
    }
    let token = tokens::token(arena, TokenId::T_BOOLEAN_AND, "&&");
    Some(
        ExprBinaryBooleanAnd {
            left: Some(inverted_left),
            op_tkn: Some(tokens::with_trivia(arena, token, operator_trivia)),
            right: Some(inverted_right),
            ..Default::default()
        }
        .node(arena),
    )
}

fn is_logical(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::ExprBinaryBooleanAnd(_)
            | Node::ExprBinaryBooleanOr(_)
            | Node::ExprBinaryLogicalAnd(_)
            | Node::ExprBinaryLogicalOr(_)
            | Node::ExprBinaryLogicalXor(_)
    )
}

/// Whether an operand has a negation that keeps its value.
fn invertible(node: &Node<'_>) -> bool {
    match node {
        Node::ExprBooleanNot(operand) => operand.expr.as_ref().is_some_and(binds_tighter_than_and),
        _ => true,
    }
}

/// Negates an operand: a `!` is dropped, an ordering comparison of two proven
/// ints flips its operator, and anything else goes through boolexpr::negate.
fn invert<'a>(arena: &'a Arena, node: Node<'a>, int_orderings: &HashSet<usize>) -> Node<'a> {
    if int_orderings.contains(&node_id(&node)) {
        return invert_int_ordering(arena, node);
    }
    let Node::ExprBooleanNot(negation) = node else {
        return boolexpr::negate(arena, node);
    };
    let Some(mut inner) = negation.expr.take() else {
        return Node::ExprBooleanNot(negation);
    };
    let trivia = negation
        .exclamation_tkn
        .and_then(|exclamation| exclamation.free_floating);
    nodewalk::set_leading_trivia(arena, &mut inner, trivia);
    inner
}

/// The opposite ordering comparison, the exact negation for two ints.
fn invert_int_ordering<'a>(arena: &'a Arena, node: Node<'a>) -> Node<'a> {
    match node {
        Node::ExprBinarySmaller(comparison) => ExprBinaryGreaterOrEqual {
            left: comparison.left.take(),
            op_tkn: Some(operator(arena, comparison.op_tkn, TokenId::T_IS_GREATER_OR_EQUAL, ">=")),
            right: comparison.right.take(),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinarySmallerOrEqual(comparison) => ExprBinaryGreater {
            left: comparison.left.take(),
            op_tkn: Some(operator(arena, comparison.op_tkn, TokenId::char(b'>'), ">")),
            right: comparison.right.take(),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinaryGreater(comparison) => ExprBinarySmallerOrEqual {
            left: comparison.left.take(),
            op_tkn: Some(operator(arena, comparison.op_tkn, TokenId::T_IS_SMALLER_OR_EQUAL, "<=")),
            right: comparison.right.take(),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinaryGreaterOrEqual(comparison) => ExprBinarySmaller {
            left: comparison.left.take(),
            op_tkn: Some(operator(arena, comparison.op_tkn, TokenId::char(b'<'), "<")),
            right: comparison.right.take(),
            ..Default::default()
        }
        .node(arena),
        other => other,
    }
}

/// The ordering comparisons of the tree whose operands are both proven int, by address.
fn int_orderings<'a>(root: &Node<'a>, context: &FileContext<'a>) -> HashSet<usize> {
    let resolver = LazyResolver::cached(root, context);
    let both_int = |left: &Option<Node<'_>>, right: &Option<Node<'_>>| {
        left.as_ref().is_some_and(|left| resolver.kind(left) == Kind::Int)
            && right.as_ref().is_some_and(|right| resolver.kind(right) == Kind::Int)
    };
    let mut found = HashSet::new();
    nodewalk::inspect(root, &mut |node| {
        let int = match node {
            Node::ExprBinarySmaller(comparison) => both_int(&comparison.left, &comparison.right),
            Node::ExprBinarySmallerOrEqual(comparison) => both_int(&comparison.left, &comparison.right),
            Node::ExprBinaryGreater(comparison) => both_int(&comparison.left, &comparison.right),
            Node::ExprBinaryGreaterOrEqual(comparison) => both_int(&comparison.left, &comparison.right),
            _ => false,
        };
        if int {
            found.insert(node_id(node));
        }
        true
    });
    found
}

fn operator<'a>(arena: &'a Arena, original: Option<&'a Token<'a>>, id: TokenId, value: &str) -> &'a Token<'a> {
    let replacement = tokens::token(arena, id, value);
    tokens::with_trivia(arena, replacement, original.and_then(|original| original.free_floating))
}

fn binds_tighter_than_and(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::ExprVariable(_)
            | Node::ExprPropertyFetch(_)
            | Node::ExprNullsafePropertyFetch(_)
            | Node::ExprStaticPropertyFetch(_)
            | Node::ExprArrayDimFetch(_)
            | Node::ExprConstFetch(_)
            | Node::ExprClassConstFetch(_)
            | Node::ExprFunctionCall(_)
            | Node::ExprMethodCall(_)
            | Node::ExprNullsafeMethodCall(_)
            | Node::ExprStaticCall(_)
            | Node::ExprIsset(_)
            | Node::ExprEmpty(_)
            | Node::ExprBrackets(_)
            | Node::ExprInstanceOf(_)
            | Node::ExprBooleanNot(_)
            | Node::ExprCastBool(_)
            | Node::ScalarString(_)
            | Node::ScalarLnumber(_)
            | Node::ScalarDnumber(_)
    )
}
