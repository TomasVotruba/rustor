//! Spells the `<>` operator as the common `!=`. PHP treats both as the same
//! loose inequality, so only the spelling changes.

use php_parser::ast::Node;
use php_parser::visitor::walk_mut::walk_mut;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::tokens;

/// Replaces `$a <> $b` with `$a != $b`.
pub struct CommonNotEqual;

impl Rule for CommonNotEqual {
    fn name(&self) -> &'static str {
        "common-not-equal"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        walk_mut(root, &mut |node| {
            if let Node::ExprBinaryNotEqual(not_equal) = node
                && let Some(operator) = not_equal.op_tkn.as_mut()
                && operator.bytes() == b"<>"
            {
                *operator = tokens::with_value(context.arena, operator, "!=");
                changed = true;
            }
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn spells_not_equal_diamond_as_bang_equal() {
        assert_rule(
            &CommonNotEqual,
            "<?php\nreturn $one <> $two;",
            "<?php\nreturn $one != $two;",
        );
    }

    #[test]
    fn keeps_the_line_break_before_the_operator() {
        assert_rule(
            &CommonNotEqual,
            "<?php\nreturn $one\n    <> $two;",
            "<?php\nreturn $one\n    != $two;",
        );
    }

    #[test]
    fn keeps_an_existing_bang_equal() {
        assert_rule(
            &CommonNotEqual,
            "<?php\nreturn $one  !=  $two;",
            "<?php\nreturn $one  !=  $two;",
        );
    }
}
