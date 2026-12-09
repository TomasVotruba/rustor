//! Renames tap(), removed in Pest 3.0, to defer() in a higher order test - port
//! of Rector's TapToDeferRector.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::pest::{is_rooted_in_test_call, method_call_named, rename_method};

/// Turns `it(...)->tap(...)` into `it(...)->defer(...)`.
pub struct PestTapToDefer;

impl Rule for PestTapToDefer {
    fn name(&self) -> &'static str {
        "pest-tap-to-defer"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let matched = method_call_named(node, &["tap"])
                .is_some_and(|call| call.var.as_ref().is_some_and(is_rooted_in_test_call));
            if matched && let Node::ExprMethodCall(call) = node {
                rename_method(context.arena, call, "defer");
                changed = true;
            }
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::PestTapToDefer;
    use rustor_base::testing::assert_rule;

    #[test]
    fn renames_tap_in_a_test_chain() {
        assert_rule(
            &PestTapToDefer,
            "<?php\nit('creates admins')\n    ->skip(false)\n    ->tap(fn () => $this->artisan('user:create'));",
            "<?php\nit('creates admins')\n    ->skip(false)\n    ->defer(fn () => $this->artisan('user:create'));",
        );
    }

    #[test]
    fn leaves_tap_outside_a_test_chain_untouched() {
        assert_rule(
            &PestTapToDefer,
            "<?php\ncollect([1, 2])->tap(fn ($items) => $items);",
            "<?php\ncollect([1, 2])->tap(fn ($items) => $items);",
        );
    }
}
