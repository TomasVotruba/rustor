//! Lifts the assignment out of both ternary branches, so
//! `$value ? $a = 1 : $a = 0;` becomes `$a = $value ? 1 : 0;`.

use php_parser::ast::{Arena, ExprAssign, IntoNode, Node};
use php_parser::token::{Token, TokenId};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk;
use rustor_base::rule::internal::tokens;

/// Rewrites a ternary statement whose both branches assign the same plain
/// variable. Only a ternary standing as a statement of its own is touched.
pub struct TernaryConditionVariableAssignment;

impl Rule for TernaryConditionVariableAssignment {
    fn name(&self) -> &'static str {
        "ternary-condition-variable-assignment"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            if let Node::StmtExpression(statement) = node
                && statement.expr.as_ref().is_some_and(can_lift)
                && let Some(expression) = statement.expr.take()
            {
                statement.expr = Some(lift(arena, expression));
                changed = true;
            }
            true
        });
        changed
    }
}

fn can_lift(node: &Node<'_>) -> bool {
    let Node::ExprTernary(ternary) = node else {
        return false;
    };
    let Some(Node::ExprAssign(if_true)) = &ternary.if_true else {
        return false;
    };
    let Some(Node::ExprAssign(if_false)) = &ternary.if_false else {
        return false;
    };
    let (Some(true_name), Some(false_name)) = (variable_name(&if_true.var), variable_name(&if_false.var)) else {
        return false;
    };
    if true_name != false_name {
        return false;
    }
    // a ternary or assignment left in the else branch would bind differently
    if if_false.expr.as_ref().is_none_or(needs_parentheses) {
        return false;
    }
    if ternary.cond.as_ref().and_then(nodewalk::leading_token).is_none() {
        return false;
    }
    // the dropped variable and `=` tokens must carry no comment
    let dropped = [
        if_true.var.as_ref().and_then(nodewalk::leading_token),
        if_true.equal_tkn,
        if_false.var.as_ref().and_then(nodewalk::leading_token),
        if_false.equal_tkn,
    ];
    !dropped.into_iter().any(has_comment)
}

fn lift<'a>(arena: &'a Arena, mut node: Node<'a>) -> Node<'a> {
    let Node::ExprTernary(ternary) = &mut node else {
        return node;
    };
    let (Some(Node::ExprAssign(if_true)), Some(Node::ExprAssign(if_false))) =
        (ternary.if_true.take(), ternary.if_false.take())
    else {
        return node;
    };
    let condition_trivia = ternary
        .cond
        .as_ref()
        .and_then(nodewalk::leading_token)
        .and_then(|token| token.free_floating);
    if let Some(condition) = ternary.cond.as_mut() {
        nodewalk::set_leading_trivia(arena, condition, tokens::whitespace(arena, " "));
    }
    let mut variable = if_true.var.take();
    if let Some(variable) = variable.as_mut() {
        nodewalk::set_leading_trivia(arena, variable, condition_trivia);
    }
    ternary.if_true = if_true.expr.take();
    ternary.if_false = if_false.expr.take();
    ExprAssign {
        var: variable,
        equal_tkn: if_true.equal_tkn,
        expr: Some(node),
        ..Default::default()
    }
    .node(arena)
}

fn variable_name<'a>(node: &Option<Node<'a>>) -> Option<&'a [u8]> {
    let Some(Node::ExprVariable(variable)) = node else {
        return None;
    };
    let Some(Node::Identifier(identifier)) = &variable.name else {
        return None;
    };
    identifier.value
}

fn needs_parentheses(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::ExprTernary(_)
            | Node::ExprYield(_)
            | Node::ExprYieldFrom(_)
            | Node::ExprAssign(_)
            | Node::ExprAssignReference(_)
            | Node::ExprAssignBitwiseAnd(_)
            | Node::ExprAssignBitwiseOr(_)
            | Node::ExprAssignBitwiseXor(_)
            | Node::ExprAssignCoalesce(_)
            | Node::ExprAssignConcat(_)
            | Node::ExprAssignDiv(_)
            | Node::ExprAssignMinus(_)
            | Node::ExprAssignMod(_)
            | Node::ExprAssignMul(_)
            | Node::ExprAssignPlus(_)
            | Node::ExprAssignPow(_)
            | Node::ExprAssignShiftLeft(_)
            | Node::ExprAssignShiftRight(_)
    )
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
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn lifts_the_shared_assignment_out_of_both_branches() {
        assert_rule(
            &TernaryConditionVariableAssignment,
            r#"<?php
function ternary($value)
{
    $value ? $a = 1 : $a = 0;
}
"#,
            r#"<?php
function ternary($value)
{
    $a = $value ? 1 : 0;
}
"#,
        );
    }

    #[test]
    fn keeps_the_leading_comment() {
        assert_rule(
            &TernaryConditionVariableAssignment,
            r#"<?php
// pick one
$value > 1 ? $a = foo() : $a = [];
"#,
            r#"<?php
// pick one
$a = $value > 1 ? foo() : [];
"#,
        );
    }

    #[test]
    fn skips_different_variable_names() {
        assert_rule(
            &TernaryConditionVariableAssignment,
            r#"<?php
$value ? $a = 1 : $b = 0;
"#,
            r#"<?php
$value ? $a = 1 : $b = 0;
"#,
        );
    }

    #[test]
    fn skips_a_branch_without_assignment() {
        assert_rule(
            &TernaryConditionVariableAssignment,
            r#"<?php
$value ? 1 : $a = 0;
"#,
            r#"<?php
$value ? 1 : $a = 0;
"#,
        );
    }

    #[test]
    fn skips_a_ternary_whose_value_is_used() {
        assert_rule(
            &TernaryConditionVariableAssignment,
            r#"<?php
$x = $value ? $a = 1 : $a = 0;
"#,
            r#"<?php
$x = $value ? $a = 1 : $a = 0;
"#,
        );
    }

    #[test]
    fn skips_a_property_target() {
        assert_rule(
            &TernaryConditionVariableAssignment,
            r#"<?php
$value ? $this->a = 1 : $this->a = 0;
"#,
            r#"<?php
$value ? $this->a = 1 : $this->a = 0;
"#,
        );
    }

    #[test]
    fn skips_an_else_branch_assigning_further() {
        assert_rule(
            &TernaryConditionVariableAssignment,
            r#"<?php
$value ? $a = 1 : $a = $b = 0;
"#,
            r#"<?php
$value ? $a = 1 : $a = $b = 0;
"#,
        );
    }

    #[test]
    fn skips_a_comment_that_would_be_dropped() {
        assert_rule(
            &TernaryConditionVariableAssignment,
            r#"<?php
$value ? $a = 1 : /* zero */ $a = 0;
"#,
            r#"<?php
$value ? $a = 1 : /* zero */ $a = 0;
"#,
        );
    }
}
