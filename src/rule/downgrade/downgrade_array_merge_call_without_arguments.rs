//! Downgrades an argument-less `array_merge()` or `array_merge_recursive()`, allowed since PHP 7.4, to a call
//! passing an empty array, which returns the same empty array on older versions.

use php_parser::ast::{Argument, ExprArray, IntoNode, Node, Vec};

use crate::rector::{FileContext, Rule};
use crate::rule::internal::funccall::single_name_part;
use crate::rule::internal::nodeutil::text;
use crate::rule::internal::nodewalk::inspect_mut;
use crate::rule::internal::tokens;

/// Adds `[]` to an argument-less `array_merge()`.
pub struct DowngradeArrayMergeCallWithoutArguments;

impl Rule for DowngradeArrayMergeCallWithoutArguments {
    fn name(&self) -> &'static str {
        "downgrade-array-merge-call-without-arguments"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::ExprFunctionCall(call) = node else {
                return true;
            };
            if !call.args.as_deref().unwrap_or_default().is_empty() || call.open_parenthesis_tkn.is_none() {
                return true;
            }
            let Some(part) = single_name_part(call.function.as_ref()) else {
                return true;
            };
            let name = text(part.value).to_ascii_lowercase();
            if name != "array_merge" && name != "array_merge_recursive" {
                return true;
            }
            let array = ExprArray {
                open_bracket_tkn: Some(tokens::char_token(arena, b'[')),
                close_bracket_tkn: Some(tokens::char_token(arena, b']')),
                ..Default::default()
            }
            .node(arena);
            let mut arguments = Vec::new_in(arena);
            arguments.push(
                Argument {
                    expr: Some(array),
                    ..Default::default()
                }
                .node(arena),
            );
            call.args = Some(arguments);
            changed = true;
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeArrayMergeCallWithoutArguments;
    use crate::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(
            &DowngradeArrayMergeCallWithoutArguments,
            Version::new(8, 4),
            source,
            expected,
        );
    }

    #[test]
    fn adds_an_empty_array_to_array_merge() {
        check("<?php array_merge();", "<?php array_merge([]);");
    }

    #[test]
    fn adds_an_empty_array_to_array_merge_recursive() {
        check("<?php array_merge_recursive();", "<?php array_merge_recursive([]);");
    }

    #[test]
    fn leaves_a_call_with_an_argument_untouched() {
        check(
            "<?php array_merge($array); array_merge_recursive([], $array);",
            "<?php array_merge($array); array_merge_recursive([], $array);",
        );
    }

    #[test]
    fn leaves_a_first_class_callable_untouched() {
        check("<?php $merge = array_merge(...);", "<?php $merge = array_merge(...);");
    }

    #[test]
    fn leaves_another_function_untouched() {
        check("<?php array_values();", "<?php array_values();");
    }
}
