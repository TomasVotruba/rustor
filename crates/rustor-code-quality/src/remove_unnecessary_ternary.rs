//! Replaces a ternary that only maps its condition to true/false with the
//! condition itself: `$a === $b ? true : false` becomes `$a === $b` and
//! `... ? false : true` its negation. A condition the flow pass cannot prove bool
//! is cast with `(bool)`. A negated ordering comparison flips its operator only
//! when both operands are proven int; anything else gains a `!` instead.
//! Brackets around the ternary go when the result is a `!`, cast or call.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{
    Arena, ExprBinaryGreater, ExprBinaryGreaterOrEqual, ExprBinarySmaller, ExprBinarySmallerOrEqual, IntoNode, Node,
};
use php_parser::token::{Token, TokenId};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::is_binary_operation;
use rustor_base::rule::internal::flow::Type;
use rustor_base::rule::internal::nodeutil::node_id;
use rustor_base::rule::internal::types::Types;
use rustor_base::rule::internal::{boolexpr, nodewalk, tokens};

/// Removes a ternary whose branches are the true and false literals.
pub struct RemoveUnnecessaryTernary;

/// What replaces a ternary, decided while the types reads the tree.
#[derive(Clone, Copy)]
enum Plan {
    /// The condition, proven bool
    Keep,
    /// The condition through `boolexpr::cast`
    Cast,
    /// The opposite ordering comparison of two proven ints
    InvertOrdering,
    /// The operand of a `!` proven bool
    DropNot,
    /// The condition through `boolexpr::negate`
    Negate,
}

impl Rule for RemoveUnnecessaryTernary {
    fn name(&self) -> &'static str {
        "remove-unnecessary-ternary"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut plans: HashMap<usize, Plan> = HashMap::new();
        {
            let types = context.file_object_types(root);
            nodewalk::inspect(root, &mut |node| {
                if let Some(plan) = plan(&types, node) {
                    plans.insert(node_id(node), plan);
                }
                true
            });
        }
        if plans.is_empty() {
            return false;
        }
        let unwrappable = unwrappable_brackets(root, &plans);
        let arena = context.arena;
        nodewalk::replace(root, &mut |node| {
            if unwrappable.contains(&node_id(node))
                && let Node::ExprBrackets(brackets) = node
            {
                let leading_trivia = brackets.open_parenthesis_tkn?.free_floating;
                let inner = brackets.expr.as_mut()?;
                let plan = *plans.get(&node_id(inner))?;
                let mut result = replace_ternary(arena, inner, plan)?;
                if matches!(
                    result,
                    Node::ExprBooleanNot(_) | Node::ExprCastBool(_) | Node::ExprFunctionCall(_)
                ) {
                    nodewalk::set_leading_trivia(arena, &mut result, leading_trivia);
                    return Some(result);
                }
                brackets.expr = Some(result);
                return None;
            }
            let plan = *plans.get(&node_id(node))?;
            replace_ternary(arena, node, plan)
        });
        true
    }
}

fn replace_ternary<'a>(arena: &'a Arena, node: &mut Node<'a>, plan: Plan) -> Option<Node<'a>> {
    let Node::ExprTernary(ternary) = node else {
        return None;
    };
    let condition = ternary.cond.take()?;
    Some(match plan {
        Plan::Keep => condition,
        Plan::Cast => boolexpr::cast(arena, condition),
        Plan::InvertOrdering => invert_ordering(arena, condition),
        Plan::DropNot => drop_not(arena, condition),
        Plan::Negate => boolexpr::negate(arena, condition),
    })
}

/// Brackets around a planned ternary, with no comment past the opening one,
/// in a slot where a `!`, cast or call needs none: an argument, an assigned
/// value, a return, an array value or an operand of `&&` and `||`.
fn unwrappable_brackets(root: &Node<'_>, plans: &HashMap<usize, Plan>) -> HashSet<usize> {
    let mut unwrappable = HashSet::new();
    nodewalk::inspect(root, &mut |node| {
        let slots = match node {
            Node::Argument(n) => [n.expr.as_ref(), None],
            Node::ExprAssign(n) => [n.expr.as_ref(), None],
            Node::StmtReturn(n) => [n.expr.as_ref(), None],
            Node::ExprArrayItem(n) => [n.val.as_ref(), None],
            Node::ExprBinaryBooleanAnd(n) => [n.left.as_ref(), n.right.as_ref()],
            Node::ExprBinaryBooleanOr(n) => [n.left.as_ref(), n.right.as_ref()],
            _ => [None, None],
        };
        for slot in slots.into_iter().flatten() {
            if let Node::ExprBrackets(brackets) = slot
                && brackets
                    .expr
                    .as_ref()
                    .is_some_and(|inner| plans.contains_key(&node_id(inner)))
                && nodewalk::comment_text(slot) == nodewalk::token_comments(brackets.open_parenthesis_tkn)
            {
                unwrappable.insert(node_id(slot));
            }
        }
        true
    });
    unwrappable
}

fn plan(types: &Types<'_>, node: &Node<'_>) -> Option<Plan> {
    let Node::ExprTernary(ternary) = node else {
        return None;
    };
    let if_true = ternary.if_true.as_ref()?;
    let if_false = ternary.if_false.as_ref()?;
    let condition = ternary.cond.as_ref()?;

    // a comment on a dropped token would be lost
    if has_comment(ternary.question_tkn)
        || has_comment(ternary.colon_tkn)
        || !nodewalk::comment_text(if_true).is_empty()
        || !nodewalk::comment_text(if_false).is_empty()
    {
        return None;
    }

    if boolexpr::is_true(if_true) && boolexpr::is_false(if_false) {
        if types.bound(condition).is_some_and(Type::is_bool) {
            return Some(Plan::Keep);
        }
        return Some(Plan::Cast);
    }
    if boolexpr::is_false(if_true) && boolexpr::is_true(if_false) {
        let ordering = match condition {
            Node::ExprBinarySmaller(comparison) => Some((&comparison.left, &comparison.right)),
            Node::ExprBinarySmallerOrEqual(comparison) => Some((&comparison.left, &comparison.right)),
            Node::ExprBinaryGreater(comparison) => Some((&comparison.left, &comparison.right)),
            Node::ExprBinaryGreaterOrEqual(comparison) => Some((&comparison.left, &comparison.right)),
            _ => None,
        };
        // NaN makes the inverse of an ordering wrong unless both sides are ints, so Rector leaves it
        if let Some((Some(left), Some(right))) = ordering {
            return (types.bound(left).is_some_and(Type::is_int) && types.bound(right).is_some_and(Type::is_int))
                .then_some(Plan::InvertOrdering);
        }
        if matches!(
            condition,
            Node::ExprBinaryIdentical(_)
                | Node::ExprBinaryNotIdentical(_)
                | Node::ExprBinaryEqual(_)
                | Node::ExprBinaryNotEqual(_)
        ) {
            return Some(Plan::Negate);
        }
        // a binary operator without an inverse stays, as Rector's resolveSafeInversedClass()
        if is_binary_operation(condition) || matches!(condition, Node::ExprBinaryPipe(_)) {
            return None;
        }
        if let Node::ExprBooleanNot(boolean_not) = condition
            && boolean_not
                .expr
                .as_ref()
                .is_some_and(|inner| types.bound(inner).is_some_and(Type::is_bool))
        {
            return Some(Plan::DropNot);
        }
        return Some(Plan::Negate);
    }
    None
}

/// The opposite ordering comparison, the exact negation for two ints.
fn invert_ordering<'a>(arena: &'a Arena, condition: Node<'a>) -> Node<'a> {
    match condition {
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
        condition => condition,
    }
}

fn drop_not<'a>(arena: &'a Arena, condition: Node<'a>) -> Node<'a> {
    let Node::ExprBooleanNot(boolean_not) = condition else {
        return condition;
    };
    let Some(mut inner) = boolean_not.expr.take() else {
        return Node::ExprBooleanNot(boolean_not);
    };
    if let Some(exclamation) = boolean_not.exclamation_tkn
        && nodewalk::leading_token(&inner).is_some()
    {
        nodewalk::set_leading_trivia(arena, &mut inner, exclamation.free_floating);
    }
    inner
}

fn operator<'a>(arena: &'a Arena, original: Option<&'a Token<'a>>, id: TokenId, value: &str) -> &'a Token<'a> {
    let token = tokens::token(arena, id, value);
    tokens::with_trivia(arena, token, original.and_then(|original| original.free_floating))
}

fn has_comment(carrier: Option<&Token<'_>>) -> bool {
    carrier
        .and_then(|carrier| carrier.free_floating)
        .unwrap_or_default()
        .iter()
        .any(|trivia| trivia.id == TokenId::T_COMMENT || trivia.id == TokenId::T_DOC_COMMENT)
}

#[cfg(test)]
mod tests {
    use super::RemoveUnnecessaryTernary;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveUnnecessaryTernary, source, expected);
    }

    #[test]
    fn keeps_a_comparison_condition() {
        check(
            "<?php\n$result = $foo === $bar ? true : false;",
            "<?php\n$result = $foo === $bar;",
        );
    }

    #[test]
    fn inverts_a_comparison_condition() {
        check(
            "<?php\n$result = $foo === $bar ? false : true;",
            "<?php\n$result = $foo !== $bar;",
        );
    }

    #[test]
    fn inverts_a_loose_comparison_condition() {
        check(
            "<?php\n$result = $foo != $bar ? FALSE : TRUE;",
            "<?php\n$result = $foo == $bar;",
        );
    }

    #[test]
    fn inverts_a_bracketed_comparison_condition() {
        check(
            "<?php\n$result = ($foo === 'HTML')\n    ? false\n    : true;",
            "<?php\n$result = ($foo !== 'HTML');",
        );
    }

    #[test]
    fn keeps_an_ordering_condition_of_unknown_types() {
        let source = "<?php\n$result = $foo < $bar ? false : true;";
        check(source, source);
    }

    #[test]
    fn inverts_an_ordering_condition_of_two_int_parameters() {
        check(
            "<?php\nfunction run(int $foo, int $bar) {\n    return $foo >= $bar ? false : true;\n}",
            "<?php\nfunction run(int $foo, int $bar) {\n    return $foo < $bar;\n}",
        );
    }

    #[test]
    fn inverts_an_ordering_condition_of_an_int_parameter_and_an_int_literal() {
        check(
            "<?php\nfunction run(int $foo) {\n    return $foo > 0 ? false : true;\n}",
            "<?php\nfunction run(int $foo) {\n    return $foo <= 0;\n}",
        );
    }

    #[test]
    fn keeps_an_ordering_condition_of_a_float_parameter_which_may_be_nan() {
        let source = "<?php\nfunction run(float $foo) {\n    return $foo >= 0 ? false : true;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_ordering_condition_of_an_int_and_an_untyped_parameter() {
        let source = "<?php\nfunction run(int $foo, $bar) {\n    return $foo <= $bar ? false : true;\n}";
        check(source, source);
    }

    #[test]
    fn drops_the_brackets_of_a_negated_argument() {
        check("<?php\nrun((empty($a) ? false : true));", "<?php\nrun(!empty($a));");
    }

    #[test]
    fn keeps_a_negated_binary_condition_without_an_inverse() {
        let source = "<?php\nrun((empty($a) || empty($b) ? false : true));";
        check(source, source);
    }

    #[test]
    fn drops_the_brackets_of_an_assigned_cast() {
        check(
            "<?php\n$result = ($this->getValue() ? true : false);",
            "<?php\n$result = (bool) $this->getValue();",
        );
    }

    #[test]
    fn drops_the_brackets_of_a_returned_bool_call() {
        check(
            "<?php\nreturn (is_array($items) ? true : false);",
            "<?php\nreturn is_array($items);",
        );
    }

    #[test]
    fn keeps_the_brackets_of_a_kept_comparison() {
        check(
            "<?php\n$result = ($foo === $bar ? true : false);",
            "<?php\n$result = ($foo === $bar);",
        );
    }

    #[test]
    fn keeps_the_brackets_of_a_negation_before_instanceof() {
        check(
            "<?php\n$result = ($value ? false : true) instanceof Foo;",
            "<?php\n$result = (!$value) instanceof Foo;",
        );
    }

    #[test]
    fn keeps_a_bool_function_call() {
        check(
            "<?php\nreturn is_array($items) ? true : false;",
            "<?php\nreturn is_array($items);",
        );
    }

    #[test]
    fn casts_a_non_bool_condition() {
        check(
            "<?php\nreturn $this->getValue() ? true : false;",
            "<?php\nreturn (bool) $this->getValue();",
        );
    }

    #[test]
    fn casts_a_non_bool_binary_condition_with_brackets() {
        check(
            "<?php\nreturn $count & 4 ? true : false;",
            "<?php\nreturn (bool) ($count & 4);",
        );
    }

    #[test]
    fn negates_a_non_bool_condition() {
        check("<?php\nreturn $value ? false : true;", "<?php\nreturn !$value;");
    }

    #[test]
    fn drops_the_negation_of_a_bool_condition() {
        check(
            "<?php\nreturn !isset($value) ? false : true;",
            "<?php\nreturn isset($value);",
        );
    }

    #[test]
    fn casts_the_negated_non_bool_condition() {
        check("<?php\nreturn !$value ? false : true;", "<?php\nreturn (bool) $value;");
    }

    #[test]
    fn keeps_a_bool_parameter_condition() {
        check(
            "<?php\nfunction run(bool $value, string $name) {\n    $isTrue = $value ? true : false;\n    $isName = $name ? true : false;\n}",
            "<?php\nfunction run(bool $value, string $name) {\n    $isTrue = $value;\n    $isName = (bool) $name;\n}",
        );
    }

    #[test]
    fn keeps_a_local_assigned_a_bool() {
        check(
            "<?php\nfunction run() {\n    $order = false;\n    return $order ? true : false;\n}",
            "<?php\nfunction run() {\n    $order = false;\n    return $order;\n}",
        );
    }

    #[test]
    fn drops_the_negation_of_a_bool_parameter() {
        check(
            "<?php\nfunction run(bool $data) {\n    return ! $data ? false : true;\n}",
            "<?php\nfunction run(bool $data) {\n    return $data;\n}",
        );
    }

    #[test]
    fn casts_the_negated_nullable_bool_parameter() {
        check(
            "<?php\nfunction run(?bool $data) {\n    return !$data ? false : true;\n}",
            "<?php\nfunction run(?bool $data) {\n    return (bool) $data;\n}",
        );
    }

    #[test]
    fn keeps_the_leading_trivia() {
        check(
            "<?php\nreturn\n    $a && $b ? true : false;",
            "<?php\nreturn\n    $a && $b;",
        );
    }

    #[test]
    fn keeps_a_ternary_with_equal_branches() {
        check(
            "<?php\nreturn $a === $b ? true : true;",
            "<?php\nreturn $a === $b ? true : true;",
        );
    }

    #[test]
    fn keeps_a_ternary_with_a_non_bool_branch() {
        check(
            "<?php\nreturn $a === $b ? true : null;",
            "<?php\nreturn $a === $b ? true : null;",
        );
    }

    #[test]
    fn keeps_a_short_ternary() {
        check("<?php\nreturn $a ?: false;", "<?php\nreturn $a ?: false;");
    }

    #[test]
    fn keeps_a_ternary_with_a_comment_in_a_branch() {
        check(
            "<?php\nreturn $a === $b ? true /* yes */ : false;",
            "<?php\nreturn $a === $b ? true /* yes */ : false;",
        );
    }
}
