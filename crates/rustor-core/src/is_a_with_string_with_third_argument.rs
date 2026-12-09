//! Passes `true` as the third argument of `is_a()` when its first argument is a string: without
//! `$allow_string` the call is always false for a class name, which is never what such a call means. The
//! value must be a string literal or a non-nullable `string` parameter.

use std::collections::HashSet;

use php_parser::ast::{ExprFunctionCall, Node};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nodewalk;
use rustor_base::rule::internal::stringparam;

/// Replaces `is_a($className, Foo::class)` with `is_a($className, Foo::class, true)`.
#[derive(Default)]
pub struct IsAWithStringWithThirdArgument;

impl Rule for IsAWithStringWithThirdArgument {
    fn name(&self) -> &'static str {
        "is-a-with-string-with-third-argument"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut calls = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let checker = stringparam::Checker::new(tree);
            nodewalk::inspect(tree, &mut |node| {
                if let Some(call) = funccall::named(node, "is_a", 2)
                    // a trailing comma would sit before the added argument
                    && call.separator_tkns.as_ref().is_some_and(|separators| separators.len() == 1)
                    && let Some(Node::Argument(argument)) = call.args.as_deref().and_then(<[Node<'_>]>::first)
                    && argument.expr.as_ref().is_some_and(|expr| checker.is_string(expr))
                {
                    calls.insert(address(call));
                }
                true
            });
        }
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            if let Node::ExprFunctionCall(call) = node
                && calls.contains(&address(call))
            {
                funccall::append_true(context.arena, call);
                changed = true;
            }
            true
        });
        changed
    }
}

fn address(call: &ExprFunctionCall<'_>) -> usize {
    std::ptr::from_ref(call) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&IsAWithStringWithThirdArgument, source, expected);
    }

    #[test]
    fn adds_true_for_a_string_parameter() {
        check(
            "<?php\nfunction run(string $value, $anotherValue) {\n    $isString = is_a($value, 'stdClass');\n    $isString = is_a($value, 'stdClass', true);\n    $maybe = is_a($anotherValue, 'stdClass');\n}",
            "<?php\nfunction run(string $value, $anotherValue) {\n    $isString = is_a($value, 'stdClass', true);\n    $isString = is_a($value, 'stdClass', true);\n    $maybe = is_a($anotherValue, 'stdClass');\n}",
        );
    }

    #[test]
    fn adds_true_for_a_string_literal() {
        check(
            "<?php\nreturn is_a('App\\Foo', Bar::class);",
            "<?php\nreturn is_a('App\\Foo', Bar::class, true);",
        );
    }

    #[test]
    fn keeps_a_nullable_string_parameter() {
        let source = "<?php\nfunction run(?string $value) {\n    return is_a($value, 'stdClass');\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_object_parameter() {
        let source = "<?php\nfunction run(object $value) {\n    return is_a($value, 'stdClass');\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_trailing_comma() {
        let source = "<?php\nfunction run(string $value) {\n    return is_a($value, 'stdClass',);\n}";
        check(source, source);
    }
}
