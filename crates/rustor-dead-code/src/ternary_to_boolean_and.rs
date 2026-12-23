//! Turns `$cond ? $bool : false` into `$cond && $bool`. The middle operand must
//! provably be a bool; operands binding looser than `&&` are left alone.

use std::collections::HashSet;

use php_parser::ast::{ExprBinaryBooleanAnd, IntoNode, Node};
use php_parser::token::TokenId;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nativetype::{Kind, LazyResolver};
use rustor_base::rule::internal::nodeutil::node_id;
use rustor_base::rule::internal::{boolexpr, nodewalk, tokens};

/// Turns false-else ternaries over a bool into `&&`.
pub struct TernaryToBooleanAnd;

impl Rule for TernaryToBooleanAnd {
    fn name(&self) -> &'static str {
        "ternary-to-boolean-and"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["false"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let bool_ternaries = bool_ternaries(root, context);
        if bool_ternaries.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        nodewalk::replace(root, &mut |node| {
            if !bool_ternaries.contains(&node_id(node)) {
                return None;
            }
            let Node::ExprTernary(ternary) = node else {
                return None;
            };
            if !ternary.if_false.as_ref().is_some_and(boolexpr::is_false)
                || ternary.if_true.as_ref().is_some_and(boolexpr::is_true)
            {
                return None;
            }
            if ternary.cond.as_ref().is_some_and(binds_looser) || ternary.if_true.as_ref().is_some_and(binds_looser) {
                return None;
            }
            if !nodewalk::token_comments(ternary.colon_tkn).is_empty()
                || ternary
                    .if_false
                    .as_ref()
                    .is_some_and(|expr| !nodewalk::comment_text(expr).is_empty())
            {
                return None;
            }
            let question = ternary.question_tkn?;
            changed = true;
            let operator = tokens::with_trivia(
                arena,
                tokens::token(arena, TokenId::T_BOOLEAN_AND, "&&"),
                question.free_floating,
            );
            Some(
                ExprBinaryBooleanAnd {
                    left: ternary.cond.take(),
                    op_tkn: Some(operator),
                    right: ternary.if_true.take(),
                    ..Default::default()
                }
                .node(arena),
            )
        });
        changed
    }
}

/// The ternaries, by address, whose middle operand is provably a bool.
fn bool_ternaries<'a>(root: &Node<'a>, context: &FileContext<'a>) -> HashSet<usize> {
    let resolver = LazyResolver::cached(root, context);
    let mut found = HashSet::new();
    nodewalk::inspect(root, &mut |node| {
        if let Node::ExprTernary(ternary) = node
            && ternary.question_tkn.is_some()
            && ternary
                .if_true
                .as_ref()
                .is_some_and(|if_true| resolver.kind(if_true) == Kind::Bool)
        {
            found.insert(node_id(node));
        }
        true
    });
    found
}

/// Whether an operand would regroup when placed next to `&&`.
fn binds_looser(expr: &Node<'_>) -> bool {
    matches!(
        expr,
        Node::ExprBinaryBooleanOr(_)
            | Node::ExprBinaryCoalesce(_)
            | Node::ExprTernary(_)
            | Node::ExprBinaryLogicalAnd(_)
            | Node::ExprBinaryLogicalOr(_)
            | Node::ExprBinaryLogicalXor(_)
            | Node::ExprAssign(_)
            | Node::ExprAssignReference(_)
            | Node::ExprYield(_)
            | Node::ExprYieldFrom(_)
            | Node::ExprPrint(_)
            | Node::ExprAssignPlus(_)
            | Node::ExprAssignMinus(_)
            | Node::ExprAssignMul(_)
            | Node::ExprAssignDiv(_)
            | Node::ExprAssignConcat(_)
            | Node::ExprAssignMod(_)
            | Node::ExprAssignPow(_)
            | Node::ExprAssignCoalesce(_)
            | Node::ExprAssignBitwiseAnd(_)
            | Node::ExprAssignBitwiseOr(_)
            | Node::ExprAssignBitwiseXor(_)
            | Node::ExprAssignShiftLeft(_)
            | Node::ExprAssignShiftRight(_)
            | Node::ExprClosure(_)
            | Node::ExprArrowFunction(_)
            | Node::ExprInclude(_)
            | Node::ExprIncludeOnce(_)
            | Node::ExprRequire(_)
            | Node::ExprRequireOnce(_)
            | Node::ExprThrow(_)
    )
}

#[cfg(test)]
mod tests {
    use super::TernaryToBooleanAnd;
    use rustor_base::testing::assert_rule;

    fn assert(source: &str, expected: &str) {
        assert_rule(&TernaryToBooleanAnd, source, expected);
    }

    #[test]
    fn turns_a_false_else_ternary_over_a_bool_into_and() {
        assert(
            r"<?php
final class SomeClass
{
    public function run($value, bool $flag)
    {
        $a = $value ? $flag : false;
        $b = $value ? $this->isValid() : false;
        $c = $value ? $value > 5 : false;
    }
    private function isValid(): bool
    {
        return true;
    }
}",
            r"<?php
final class SomeClass
{
    public function run($value, bool $flag)
    {
        $a = $value && $flag;
        $b = $value && $this->isValid();
        $c = $value && $value > 5;
    }
    private function isValid(): bool
    {
        return true;
    }
}",
        );
    }

    #[test]
    fn keeps_a_ternary_whose_middle_operand_may_not_be_a_bool() {
        assert(
            r"<?php
$a = $value ? $other : false;
$b = $value ? true : false;
$c = $value ? $other > 1 : null;",
            r"<?php
$a = $value ? $other : false;
$b = $value ? true : false;
$c = $value ? $other > 1 : null;",
        );
    }

    #[test]
    fn brackets_a_looser_condition_or_operand_stays_outside_the_ternary() {
        assert(
            r"<?php
$a = ($left || $right) ? $value > 1 : false;
$b = $left or $right ? $value > 1 : false;",
            r"<?php
$a = ($left || $right) && $value > 1;
$b = $left or $right && $value > 1;",
        );
    }
}
