//! Passes `true` as the third argument of `array_search()`, so the search
//! compares with `===` instead of `==`.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::{funccall, nodewalk};

/// Replaces `array_search($value, $items)` with `array_search($value, $items, true)`.
pub struct StrictArraySearch;

impl Rule for StrictArraySearch {
    fn name(&self) -> &'static str {
        "strict-array-search"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            if funccall::named(node, "array_search", 2).is_some()
                && let Node::ExprFunctionCall(call) = node
            {
                funccall::append_true(context.arena, call);
                changed = true;
            }
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::StrictArraySearch;
    use rustor_base::testing::assert_rule;

    fn assert(source: &str, expected: &str) {
        assert_rule(&StrictArraySearch, source, expected);
    }

    #[test]
    fn adds_true_to_a_two_argument_call() {
        assert(
            "<?php\nreturn array_search($value, $items);",
            "<?php\nreturn array_search($value, $items, true);",
        );
    }

    #[test]
    fn adds_true_on_its_own_line_to_a_multiline_call() {
        assert(
            "<?php\nreturn array_search(\n    $value,\n    $items\n);",
            "<?php\nreturn array_search(\n    $value,\n    $items,\n    true\n);",
        );
    }

    #[test]
    fn adds_true_to_a_root_qualified_call() {
        assert(
            "<?php\nreturn \\array_search($value, $items);",
            "<?php\nreturn \\array_search($value, $items, true);",
        );
    }

    #[test]
    fn keeps_a_trailing_comma_after_the_added_argument() {
        assert(
            "<?php\nreturn array_search($value, $items,);",
            "<?php\nreturn array_search($value, $items, true,);",
        );
    }

    #[test]
    fn keeps_a_call_that_already_passes_the_strict_flag() {
        assert(
            "<?php\nreturn array_search($value, $items, false);",
            "<?php\nreturn array_search($value, $items, false);",
        );
    }

    #[test]
    fn keeps_a_call_with_named_arguments() {
        assert(
            "<?php\nreturn array_search(needle: $value, haystack: $items);",
            "<?php\nreturn array_search(needle: $value, haystack: $items);",
        );
    }

    #[test]
    fn keeps_a_namespaced_function() {
        assert(
            "<?php\nreturn Foo\\array_search($value, $items);",
            "<?php\nreturn Foo\\array_search($value, $items);",
        );
    }
}
