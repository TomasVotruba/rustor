//! Turns `$this->assertSame(null, $value)` into `$this->assertNull($value)`,
//! and the same for `true` and `false` and for assertNotSame().

use php_parser::ast::Node;

use crate::rector::{FileContext, Rule};
use crate::rule::internal::funccall;
use crate::rule::internal::phpunit::inspect_assert_calls;

/// A constant with its assertion and the negated one.
const ASSERTIONS: [(&str, &str, &str); 3] = [
    ("null", "assertNull", "assertNotNull"),
    ("true", "assertTrue", "assertNotTrue"),
    ("false", "assertFalse", "assertNotFalse"),
];

/// Replaces assertSame()/assertNotSame() against a bool or null constant.
pub struct AssertSameBoolNullToSpecificMethod;

impl Rule for AssertSameBoolNullToSpecificMethod {
    fn name(&self) -> &'static str {
        "assert-same-bool-null-to-specific-method"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) {
        inspect_assert_calls(context.arena, root, &mut |call| {
            let is_same = call.is_name(&["assertSame"]);
            if !is_same && !call.is_name(&["assertNotSame"]) {
                return;
            }
            let Some(arguments) = call.arguments() else {
                return;
            };
            if arguments.len() < 2 {
                return;
            }
            let Some((_, same, not_same)) = ASSERTIONS
                .iter()
                .find(|(constant, _, _)| funccall::is_constant(arguments[0], constant))
            else {
                return;
            };
            if call.set_arguments_with(|mut expressions| {
                expressions.remove(0);
                expressions
            }) {
                call.rename(if is_same { same } else { not_same });
            }
        });
    }
}
