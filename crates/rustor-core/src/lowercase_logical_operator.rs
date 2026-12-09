//! Lowercases the word logical operators AND, OR and XOR. PHP treats them
//! case-insensitively, so only the spelling changes.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::tokens;

/// Lowercases every word logical operator.
pub struct LowercaseLogicalOperator;

impl Rule for LowercaseLogicalOperator {
    fn name(&self) -> &'static str {
        "lowercase-logical-operator"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let operator = match node {
                Node::ExprBinaryLogicalAnd(node) => &mut node.op_tkn,
                Node::ExprBinaryLogicalOr(node) => &mut node.op_tkn,
                Node::ExprBinaryLogicalXor(node) => &mut node.op_tkn,
                _ => return true,
            };
            if let Some(token) = operator {
                let lower = String::from_utf8_lossy(token.bytes()).to_lowercase();
                changed |= lower.as_bytes() != token.bytes();
                *token = tokens::with_value(context.arena, token, &lower);
            }
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn lowercases_and() {
        assert_rule(
            &LowercaseLogicalOperator,
            "<?php $c = $a AND $b;",
            "<?php $c = $a and $b;",
        );
    }

    #[test]
    fn lowercases_or() {
        assert_rule(
            &LowercaseLogicalOperator,
            "<?php $c = $a OR $b;",
            "<?php $c = $a or $b;",
        );
    }

    #[test]
    fn lowercases_xor() {
        assert_rule(
            &LowercaseLogicalOperator,
            "<?php $c = $a XOR $b;",
            "<?php $c = $a xor $b;",
        );
    }

    #[test]
    fn lowercases_a_mixed_case_operator() {
        assert_rule(
            &LowercaseLogicalOperator,
            "<?php $c = $a Or $b;",
            "<?php $c = $a or $b;",
        );
    }

    #[test]
    fn leaves_an_already_lowercase_operator_untouched() {
        assert_rule(
            &LowercaseLogicalOperator,
            "<?php $c = $a and $b;",
            "<?php $c = $a and $b;",
        );
    }

    #[test]
    fn leaves_the_symbol_operators_untouched() {
        assert_rule(
            &LowercaseLogicalOperator,
            "<?php $c = $a && $b || $d;",
            "<?php $c = $a && $b || $d;",
        );
    }
}
