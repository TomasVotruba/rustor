//! Turns `$this->assertNotFalse(strpos($haystack, $needle))` into
//! `$this->assertStringContainsString($needle, $haystack)`, and assertFalse()
//! into assertStringNotContainsString(). stripos() takes the IgnoringCase
//! variants.

use php_parser::ast::Node;

use crate::rector::{FileContext, Rule};
use crate::rule::internal::funccall;
use crate::rule::internal::phpunit::{inspect_assert_calls, movable};

/// Replaces strpos() assertions with assertStringContainsString().
pub struct AssertFalseStrposToContains;

impl Rule for AssertFalseStrposToContains {
    fn name(&self) -> &'static str {
        "assert-false-strpos-to-contains"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) {
        inspect_assert_calls(context.arena, root, &mut |call| {
            let method = if call.is_name(&["assertNotFalse"]) {
                "assertStringContainsString"
            } else if call.is_name(&["assertFalse"]) {
                "assertStringNotContainsString"
            } else {
                return;
            };
            let Some(arguments) = call.arguments() else {
                return;
            };
            let Some(first) = arguments.first() else {
                return;
            };
            let (strpos_call, suffix) = match funccall::named(first, "strpos", 2) {
                Some(strpos_call) => (strpos_call, ""),
                None => match funccall::named(first, "stripos", 2) {
                    Some(stripos_call) => (stripos_call, "IgnoringCase"),
                    None => return,
                },
            };
            let strpos_arguments = strpos_call.args.as_deref().unwrap_or_default();
            if !strpos_arguments.iter().all(movable) {
                return;
            }
            if call.set_arguments_with(|mut expressions| {
                if let Node::ExprFunctionCall(strpos_call) = expressions.remove(0) {
                    let mut moved = funccall::take_argument_expressions(strpos_call);
                    moved.reverse();
                    expressions.splice(0..0, moved);
                }
                expressions
            }) {
                call.rename(&format!("{method}{suffix}"));
            }
        });
    }
}
