//! Drops the left operand of an if condition's `||` when it never holds, so
//! `if (!is_int($number) || $number > 50)` with an int-typed $number becomes
//! `if ($number > 50)`. The left operand counts only when its syntax and the
//! native types of its operands prove the value; like Rector, a call with a
//! native return type may be dropped with it, while a property, static
//! property or array fetch, whose type is unreliable, keeps it. An operand
//! carrying a comment is kept.

use std::collections::HashSet;

use php_parser::ast::Node;

use crate::rector::{FileContext, Rule};
use crate::rule::internal::alwaysbool::{self, Value};
use crate::rule::internal::funccall::adopt_leading_trivia;
use crate::rule::internal::nativetype::Resolver;
use crate::rule::internal::nodewalk::{comment_text, inspect, inspect_mut, token_comments};

/// Drops always-false left operands of if conditions' `||`.
pub struct ReduceAlwaysFalseIfOr;

impl Rule for ReduceAlwaysFalseIfOr {
    fn name(&self) -> &'static str {
        "reduce-always-false-if-or"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) {
        let mut reduced = HashSet::new();
        {
            let resolver = Resolver::new(root);
            inspect(root, &mut |node| {
                if let Node::StmtIf(if_node) = node
                    && let Some(Node::ExprBinaryBooleanOr(boolean_or)) = &if_node.cond
                    && let Some(left) = &boolean_or.left
                    && boolean_or.right.is_some()
                    && alwaysbool::evaluate(&resolver, left) == Value::False
                    && !reads_fetch(left)
                    && comment_text(left).is_empty()
                    && token_comments(boolean_or.op_tkn).is_empty()
                {
                    reduced.insert(std::ptr::from_ref(&if_node.attributes) as usize);
                }
                true
            });
        }
        if reduced.is_empty() {
            return;
        }

        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            if let Node::StmtIf(if_node) = node
                && reduced.contains(&(std::ptr::from_ref(&if_node.attributes) as usize))
                && let Some(Node::ExprBinaryBooleanOr(boolean_or)) = &mut if_node.cond
                && let (Some(left), Some(mut right)) = (boolean_or.left.take(), boolean_or.right.take())
            {
                adopt_leading_trivia(arena, &mut right, &left);
                if_node.cond = Some(right);
            }
            true
        });
    }
}

/// Whether an expression reads a property, a static property or an array item.
fn reads_fetch(expr: &Node<'_>) -> bool {
    let mut found = false;
    inspect(expr, &mut |node| {
        if matches!(
            node,
            Node::ExprPropertyFetch(_)
                | Node::ExprNullsafePropertyFetch(_)
                | Node::ExprStaticPropertyFetch(_)
                | Node::ExprArrayDimFetch(_)
        ) {
            found = true;
        }
        !found
    });
    found
}

#[cfg(test)]
mod tests {
    use super::ReduceAlwaysFalseIfOr;
    use crate::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&ReduceAlwaysFalseIfOr, source, expected);
    }

    #[test]
    fn drops_a_never_holding_type_check() {
        check(
            "<?php\nfunction run(int $number)\n{\n    if (! is_int($number) || $number > 50) {\n        return 'yes';\n    }\n\n    return 'no';\n}",
            "<?php\nfunction run(int $number)\n{\n    if ($number > 50) {\n        return 'yes';\n    }\n\n    return 'no';\n}",
        );
    }

    #[test]
    fn drops_a_false_literal_and_a_different_literal_comparison() {
        check(
            "<?php\nif (false || $a) {\n}\nif (1 === 2 || $b) {\n}",
            "<?php\nif ($a) {\n}\nif ($b) {\n}",
        );
    }

    #[test]
    fn keeps_a_check_on_an_untyped_parameter() {
        check(
            "<?php\nfunction run($number)\n{\n    if (! is_int($number) || $number > 50) {\n        return 'yes';\n    }\n}",
            "<?php\nfunction run($number)\n{\n    if (! is_int($number) || $number > 50) {\n        return 'yes';\n    }\n}",
        );
    }

    #[test]
    fn drops_a_negated_call_returning_an_object() {
        check(
            "<?php\nclass SomeClass\n{\n    public function run($number)\n    {\n        if (! $this->get() || $number > 50) {\n        }\n    }\n\n    private function get(): \\DateTime\n    {\n        return new \\DateTime();\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function run($number)\n    {\n        if ($number > 50) {\n        }\n    }\n\n    private function get(): \\DateTime\n    {\n        return new \\DateTime();\n    }\n}",
        );
    }

    #[test]
    fn keeps_an_operand_reading_a_property() {
        check(
            "<?php\nfunction run(int $number, $object)\n{\n    if (! is_int($object->value) || $number > 50) {\n    }\n}",
            "<?php\nfunction run(int $number, $object)\n{\n    if (! is_int($object->value) || $number > 50) {\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_left_operand_that_may_hold() {
        check(
            "<?php\nfunction run(int $number)\n{\n    if (is_int($number) || $number > 50) {\n    }\n}",
            "<?php\nfunction run(int $number)\n{\n    if (is_int($number) || $number > 50) {\n    }\n}",
        );
    }
}
