//! Drops arithmetic that cannot change a number: `$x + 0`, `$x - 0`, `$x * 1`,
//! `1 * $x`, `$x / 1` become `$x`, `0 - $x` becomes `-$x`, and `$x += 0;` style
//! assigns lose their operation. Both operands must provably be numbers, and
//! adding zero or subtracting from it is kept on a float, where it flips a
//! negative zero.

use std::collections::HashMap;

use php_parser::ast::{Arena, ExprUnaryMinus, Identifier, IntoNode, Node};
use php_parser::token::Token;
use php_parser::visitor::walk::for_each_child;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nativetype::{Kind, LazyResolver, Resolver, is_int_literal};
use rustor_base::rule::internal::nodewalk::{comment_text, leading_token, replace, set_leading_trivia, token_comments};
use rustor_base::rule::internal::tokens::{self, whitespace_only};

/// Removes additions of zero and multiplications by one.
#[derive(Default)]
pub struct RemoveDeadZeroAndOneOperation;

impl RemoveDeadZeroAndOneOperation {
    pub fn new() -> Self {
        RemoveDeadZeroAndOneOperation
    }
}

impl Rule for RemoveDeadZeroAndOneOperation {
    fn name(&self) -> &'static str {
        "remove-dead-zero-and-one-operation"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["0", "1"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut plans = HashMap::new();
        {
            let resolver = LazyResolver::new(root);
            plan_children(&resolver, root, &mut plans);
        }
        if plans.is_empty() {
            return false;
        }
        let arena = context.arena;
        replace(root, &mut |child| {
            let steps = plans.get(&address(child))?;
            let mut result = placeholder(arena);
            std::mem::swap(&mut result, child);
            for step in steps {
                result = apply_step(arena, result, *step);
            }
            tighten_brackets(arena, &mut result);
            Some(result)
        });
        true
    }
}

/// What a dead operation stands for.
#[derive(Clone, Copy)]
enum Step {
    /// The left operand, or the assigned variable
    Left,
    /// The right operand, carrying the dropped left one's leading trivia
    Right,
    /// `-` and the right operand
    Negate,
}

/// Records the reductions of every node under parent, offered in the order
/// the replacing walk offers them.
fn plan_children(resolver: &Resolver<'_, '_>, parent: &Node<'_>, plans: &mut HashMap<usize, Vec<Step>>) {
    for_each_child(parent, &mut |child| plan_node(resolver, child, plans));
}

fn plan_node(resolver: &Resolver<'_, '_>, node: &Node<'_>, plans: &mut HashMap<usize, Vec<Step>>) {
    let mut steps = Vec::new();
    let mut result = node;
    // the kept operand may carry a dead operation of its own, `0 + 5 + 0`
    while let Some((step, next)) = reduce(resolver, result) {
        steps.push(step);
        result = next;
        if matches!(step, Step::Negate) {
            break;
        }
    }
    if steps.is_empty() {
        plan_children(resolver, node, plans);
        return;
    }
    let negated = matches!(steps.last(), Some(Step::Negate));
    plans.insert(address(node), steps);
    if negated {
        // the new unary minus offers its operand
        plan_node(resolver, result, plans);
    } else {
        plan_children(resolver, result, plans);
    }
}

/// What a dead operation stands for, and the node it keeps.
fn reduce<'t, 'a>(resolver: &Resolver<'_, '_>, node: &'t Node<'a>) -> Option<(Step, &'t Node<'a>)> {
    if !token_comments(operator_token(node)).is_empty() {
        return None;
    }
    match node {
        Node::ExprBinaryPlus(n) => plus_or_minus(resolver, n.left.as_ref()?, n.right.as_ref()?, false),
        Node::ExprBinaryMinus(n) => plus_or_minus(resolver, n.left.as_ref()?, n.right.as_ref()?, true),
        Node::ExprBinaryMul(n) => mul_or_div(resolver, n.left.as_ref()?, n.right.as_ref()?, false),
        Node::ExprBinaryDiv(n) => mul_or_div(resolver, n.left.as_ref()?, n.right.as_ref()?, true),
        Node::ExprAssignPlus(n) => assign_op(resolver, n.var.as_ref()?, n.expr.as_ref()?, "0", Kind::Int),
        Node::ExprAssignMinus(n) => assign_op(resolver, n.var.as_ref()?, n.expr.as_ref()?, "0", Kind::Unknown),
        Node::ExprAssignMul(n) => assign_op(resolver, n.var.as_ref()?, n.expr.as_ref()?, "1", Kind::Unknown),
        Node::ExprAssignDiv(n) => assign_op(resolver, n.var.as_ref()?, n.expr.as_ref()?, "1", Kind::Unknown),
        _ => None,
    }
}

fn plus_or_minus<'t, 'a>(
    resolver: &Resolver<'_, '_>,
    left: &'t Node<'a>,
    right: &'t Node<'a>,
    is_minus: bool,
) -> Option<(Step, &'t Node<'a>)> {
    let (left_kind, right_kind) = (resolver.kind(left), resolver.kind(right));
    if !left_kind.is_number() || !right_kind.is_number() {
        return None;
    }
    if is_int_literal(left, "0") {
        if right_kind != Kind::Int || !comment_text(left).is_empty() {
            return None;
        }
        if is_minus {
            return can_negate(left, right).then_some((Step::Negate, right));
        }
        return Some((Step::Right, right));
    }
    if !is_int_literal(right, "0") || !comment_text(right).is_empty() {
        return None;
    }
    if !is_minus && left_kind != Kind::Int {
        return None;
    }
    Some((Step::Left, left))
}

fn mul_or_div<'t, 'a>(
    resolver: &Resolver<'_, '_>,
    left: &'t Node<'a>,
    right: &'t Node<'a>,
    is_div: bool,
) -> Option<(Step, &'t Node<'a>)> {
    if !resolver.kind(left).is_number() || !resolver.kind(right).is_number() {
        return None;
    }
    if !is_div && is_int_literal(left, "1") {
        if !comment_text(left).is_empty() {
            return None;
        }
        return Some((Step::Right, right));
    }
    if !is_int_literal(right, "1") || !comment_text(right).is_empty() {
        return None;
    }
    Some((Step::Left, left))
}

/// Reduces `$x op= literal` to `$x` when the variable is a number, and of the
/// required kind when one is given.
fn assign_op<'t, 'a>(
    resolver: &Resolver<'_, '_>,
    variable: &'t Node<'a>,
    operand: &'t Node<'a>,
    literal: &str,
    required: Kind,
) -> Option<(Step, &'t Node<'a>)> {
    if !is_int_literal(operand, literal) || !comment_text(operand).is_empty() {
        return None;
    }
    let kind = resolver.kind(variable);
    if !kind.is_number() || (required != Kind::Unknown && kind != required) {
        return None;
    }
    Some((Step::Left, variable))
}

/// Whether `0 - $x` may become `-$x`. Only a simple operand is negated, so the
/// unary minus cannot regroup with an operator inside it.
fn can_negate(zero: &Node<'_>, operand: &Node<'_>) -> bool {
    if !matches!(
        operand,
        Node::ExprVariable(_)
            | Node::ExprBrackets(_)
            | Node::ScalarLnumber(_)
            | Node::ScalarDnumber(_)
            | Node::ExprFunctionCall(_)
            | Node::ExprMethodCall(_)
            | Node::ExprStaticCall(_)
            | Node::ExprPropertyFetch(_)
            | Node::ExprStaticPropertyFetch(_)
            | Node::ExprArrayDimFetch(_)
    ) {
        return false;
    }
    let operand_leading = leading_token(operand);
    leading_token(zero).is_some() && operand_leading.is_some() && token_comments(operand_leading).is_empty()
}

/// Moves the operand a step keeps out of the operation.
fn apply_step<'a>(arena: &'a Arena, node: Node<'a>, step: Step) -> Node<'a> {
    let (left, right) = match node {
        Node::ExprBinaryPlus(n) => (n.left.take(), n.right.take()),
        Node::ExprBinaryMinus(n) => (n.left.take(), n.right.take()),
        Node::ExprBinaryMul(n) => (n.left.take(), n.right.take()),
        Node::ExprBinaryDiv(n) => (n.left.take(), n.right.take()),
        Node::ExprAssignPlus(n) => (n.var.take(), n.expr.take()),
        Node::ExprAssignMinus(n) => (n.var.take(), n.expr.take()),
        Node::ExprAssignMul(n) => (n.var.take(), n.expr.take()),
        Node::ExprAssignDiv(n) => (n.var.take(), n.expr.take()),
        other => return other,
    };
    let (Some(left), Some(mut right)) = (left, right) else {
        return placeholder(arena);
    };
    match step {
        Step::Left => left,
        Step::Right => {
            // the surviving operand carries the dropped one's leading trivia
            if let Some(dropped) = leading_token(&left)
                && leading_token(&right).is_some()
            {
                set_leading_trivia(arena, &mut right, dropped.free_floating);
            }
            right
        }
        Step::Negate => {
            let trivia = leading_token(&left).and_then(|zero| zero.free_floating);
            let minus = arena.alloc(Token {
                free_floating: trivia,
                ..*tokens::char_token(arena, b'-')
            });
            set_leading_trivia(arena, &mut right, None);
            ExprUnaryMinus {
                minus_tkn: Some(minus),
                expr: Some(right),
                ..Default::default()
            }
            .node(arena)
        }
    }
}

/// Drops the spacing inside the brackets of a surviving operand: Rector prints
/// the operand within and lets the printer add brackets afresh.
fn tighten_brackets<'a>(arena: &'a Arena, kept: &mut Node<'a>) {
    let Node::ExprBrackets(brackets) = kept else {
        return;
    };
    let Some(close) = brackets.close_parenthesis_tkn else {
        return;
    };
    let Some(inner) = &mut brackets.expr else {
        return;
    };
    let Some(inner_leading) = leading_token(inner) else {
        return;
    };
    if whitespace_only(inner_leading.free_floating) && whitespace_only(close.free_floating) {
        set_leading_trivia(arena, inner, None);
        brackets.close_parenthesis_tkn = Some(tokens::with_trivia(arena, close, None));
    }
}

fn operator_token<'a>(node: &Node<'a>) -> Option<&'a Token<'a>> {
    match node {
        Node::ExprBinaryPlus(n) => n.op_tkn,
        Node::ExprBinaryMinus(n) => n.op_tkn,
        Node::ExprBinaryMul(n) => n.op_tkn,
        Node::ExprBinaryDiv(n) => n.op_tkn,
        Node::ExprAssignPlus(n) => n.equal_tkn,
        Node::ExprAssignMinus(n) => n.equal_tkn,
        Node::ExprAssignMul(n) => n.equal_tkn,
        Node::ExprAssignDiv(n) => n.equal_tkn,
        _ => None,
    }
}

/// A stand-in left in the slot a node is moved out of.
fn placeholder(arena: &Arena) -> Node<'_> {
    Identifier::default().node(arena)
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

#[cfg(test)]
mod tests {
    use super::RemoveDeadZeroAndOneOperation;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveDeadZeroAndOneOperation::new(), source, expected);
    }

    #[test]
    fn drops_dead_operations_on_an_int_parameter() {
        check(
            "<?php
function run(int $value)
{
    $a = $value + 0;
    $b = 0 + $value;
    $c = $value - 0;
    $d = 0 - $value;
    $e = $value * 1;
    $f = 1 * $value;
    $g = $value / 1;
    $h = 0 + 5 + 0;
}",
            "<?php
function run(int $value)
{
    $a = $value;
    $b = $value;
    $c = $value;
    $d = -$value;
    $e = $value;
    $f = $value;
    $g = $value;
    $h = 5;
}",
        );
    }

    #[test]
    fn drops_the_spacing_inside_the_brackets_of_a_surviving_operand() {
        check(
            "<?php\nfunction run()\n{\n    $a = 1 * ( 2 + 3 ) * 4;\n}",
            "<?php\nfunction run()\n{\n    $a = (2 + 3) * 4;\n}",
        );
    }

    #[test]
    fn keeps_adding_zero_to_a_float_which_normalizes_negative_zero() {
        check(
            "<?php
function run(float $value)
{
    $a = $value + 0;
    $b = 0 - $value;
    $c = $value * 1;
}",
            "<?php
function run(float $value)
{
    $a = $value + 0;
    $b = 0 - $value;
    $c = $value;
}",
        );
    }

    #[test]
    fn keeps_operations_on_a_value_of_unknown_type() {
        let source = "<?php
function run($value, int $count)
{
    $a = $value + 0;
    $b = $value * 1;
    $count = 'text';
    $c = $count + 0;
}";
        check(source, source);
    }
}
