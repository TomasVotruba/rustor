//! Turns `$this->assertEquals(10.5, $value)` into
//! `$this->assertEqualsWithDelta(10.5, $value, PHP_FLOAT_EPSILON)`, and the
//! same for assertSame(). PHP 7.2+.

use php_parser::ast::{ExprConstFetch, IntoNode, Name, Node, Vec};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::name_part;
use rustor_base::rule::internal::phpunit::inspect_assert_calls;

/// Compares an expected float literal with PHP_FLOAT_EPSILON as delta.
pub struct AssertEqualsFloatToEqualsWithDelta {
    pub php_version: Option<Version>,
}

impl Rule for AssertEqualsFloatToEqualsWithDelta {
    fn name(&self) -> &'static str {
        "assert-equals-float-to-equals-with-delta"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 2)))
        {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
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
    fn adds_the_delta_to_assertsame() {
        assert_rule(
            &AssertEqualsFloatToEqualsWithDelta { php_version: None },
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertSame(10.20, $value);\n    }\n}\n",
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertEqualsWithDelta(10.20, $value, PHP_FLOAT_EPSILON);\n    }\n}\n",
        );
    }

    #[test]
    fn keeps_the_message_after_the_delta() {
        assert_rule(
            &AssertEqualsFloatToEqualsWithDelta { php_version: None },
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertEquals(10.2, $value, 'message');\n    }\n}\n",
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertEqualsWithDelta(10.2, $value, PHP_FLOAT_EPSILON, 'message');\n    }\n}\n",
        );
    }

    #[test]
    fn skips_an_int() {
        assert_rule(
            &AssertEqualsFloatToEqualsWithDelta { php_version: None },
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertEquals(10, $value);\n    }\n}\n",
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertEquals(10, $value);\n    }\n}\n",
        );
    }

    #[test]
    fn skips_a_numeric_string() {
        assert_rule(
            &AssertEqualsFloatToEqualsWithDelta { php_version: None },
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertEquals('10.20', $value);\n    }\n}\n",
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertEquals('10.20', $value);\n    }\n}\n",
        );
    }

    #[test]
    fn skips_the_old_signature_carrying_a_delta() {
        assert_rule(
            &AssertEqualsFloatToEqualsWithDelta { php_version: None },
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertEquals(10.2, $value, '', 0.1);\n    }\n}\n",
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertEquals(10.2, $value, '', 0.1);\n    }\n}\n",
        );
    }
}
