//! Drops the coversNothing() test call, removed in Pest 4 and restored in Pest 5.3.4 - port of Rector's
//! RemoveCoversNothingRector.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::replace;
use rustor_base::rule::internal::pest::{is_rooted_in_test_call, method_call_named};

/// Turns `it(...)->coversNothing()` into `it(...)`.
pub struct PestRemoveCoversNothing;

impl Rule for PestRemoveCoversNothing {
    fn name(&self) -> &'static str {
        "pest-remove-covers-nothing"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, _context: &FileContext<'a>) -> bool {
        let mut changed = false;
        replace(root, &mut |node| {
            while is_removable(node) {
                let Node::ExprMethodCall(call) = node else {
                    break;
                };
                let Some(var) = call.var.take() else {
                    break;
                };
                *node = var;
                changed = true;
            }
            None
        });
        changed
    }
}

/// Whether the node is an argument-less coversNothing() call of a test chain.
fn is_removable(node: &Node<'_>) -> bool {
    method_call_named(node, &["coversNothing"]).is_some_and(|call| {
        call.args.as_ref().is_none_or(|arguments| arguments.is_empty())
            && call.var.as_ref().is_some_and(is_rooted_in_test_call)
    })
}

#[cfg(test)]
mod tests {
    use super::PestRemoveCoversNothing;
    use rustor_base::testing::assert_rule;

    #[test]
    fn drops_covers_nothing_from_a_test() {
        assert_rule(
            &PestRemoveCoversNothing,
            "<?php\ntest('works', function () {\n})->coversNothing()->group('unit');",
            "<?php\ntest('works', function () {\n})->group('unit');",
        );
    }

    #[test]
    fn leaves_covers_nothing_with_an_argument_untouched() {
        assert_rule(
            &PestRemoveCoversNothing,
            "<?php\nit('works')->coversNothing(1);",
            "<?php\nit('works')->coversNothing(1);",
        );
    }

    #[test]
    fn leaves_covers_nothing_outside_a_test_chain_untouched() {
        assert_rule(
            &PestRemoveCoversNothing,
            "<?php\n$builder->coversNothing();",
            "<?php\n$builder->coversNothing();",
        );
    }
}
