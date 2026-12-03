//! Turns `$this->assertEquals(10.5, $value)` into
//! `$this->assertEqualsWithDelta(10.5, $value, PHP_FLOAT_EPSILON)`, and the
//! same for assertSame(). PHP 7.2+.

use php_parser::ast::{ExprConstFetch, IntoNode, Name, Node, Vec};
use php_parser::version::Version;

use crate::rector::{FileContext, Rule};
use crate::rule::internal::nodeutil::name_part;
use crate::rule::internal::phpunit::inspect_assert_calls;

/// Compares an expected float literal with PHP_FLOAT_EPSILON as delta.
pub struct AssertEqualsFloatToEqualsWithDelta {
    pub php_version: Option<Version>,
}

impl Rule for AssertEqualsFloatToEqualsWithDelta {
    fn name(&self) -> &'static str {
        "assert-equals-float-to-equals-with-delta"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 2)))
        {
            return;
        }
        let arena = context.arena;
        inspect_assert_calls(arena, root, &mut |call| {
            if !call.is_name(&["assertEquals", "assertSame"]) {
                return;
            }
            let Some(arguments) = call.arguments() else {
                return;
            };
            // a fourth argument is the delta of PHPUnit's old assertEquals() signature
            if arguments.len() < 2 || arguments.len() > 3 {
                return;
            }
            if !matches!(arguments[0], Node::ScalarDnumber(_)) {
                return;
            }
            if call.set_arguments_with(|mut expressions| {
                let mut parts = Vec::new_in(arena);
                parts.push(name_part(arena, "PHP_FLOAT_EPSILON", None));
                let name = Name {
                    parts: Some(parts),
                    ..Default::default()
                };
                let epsilon = ExprConstFetch {
                    r#const: Some(name.node(arena)),
                    ..Default::default()
                };
                expressions.insert(2, epsilon.node(arena));
                expressions
            }) {
                call.rename("assertEqualsWithDelta");
            }
        });
    }
}
