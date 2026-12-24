//! Turns `$this->assertSame(null, $value)` into `$this->assertNull($value)`,
//! and the same for `true` and `false` and for assertNotSame().

use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::phpunit::TestClasses;

/// A constant with its assertion and the negated one.
const ASSERTIONS: [(&str, &str, &str); 3] = [
    ("null", "assertNull", "assertNotNull"),
    ("true", "assertTrue", "assertNotTrue"),
    ("false", "assertFalse", "assertNotFalse"),
];

/// Replaces assertSame()/assertNotSame() against a bool or null constant.
#[derive(Default)]
pub struct AssertSameBoolNullToSpecificMethod {
    class_registry: Option<Arc<Registry>>,
}

impl AssertSameBoolNullToSpecificMethod {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for AssertSameBoolNullToSpecificMethod {
    fn name(&self) -> &'static str {
        "assert-same-bool-null-to-specific-method"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["assertsame", "assertnotsame"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        test_classes.inspect_assert_calls(context.arena, root, &mut |call| {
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
                changed = true;
                call.rename(if is_same { same } else { not_same });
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
    fn turns_assertsame_null_into_assertnull() {
        assert_rule(
            &AssertSameBoolNullToSpecificMethod::default(),
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertSame(NULL, 'something');\n    }\n}\n",
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertNull('something');\n    }\n}\n",
        );
    }

    #[test]
    fn turns_assertnotsame_false_into_assertnotfalse() {
        assert_rule(
            &AssertSameBoolNullToSpecificMethod::default(),
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertNotSame(false, 'something', 'message');\n    }\n}\n",
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertNotFalse('something', 'message');\n    }\n}\n",
        );
    }

    #[test]
    fn turns_assertsame_true_into_asserttrue() {
        assert_rule(
            &AssertSameBoolNullToSpecificMethod::default(),
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertSame(true, $value);\n    }\n}\n",
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertTrue($value);\n    }\n}\n",
        );
    }

    #[test]
    fn skips_another_expected_value() {
        assert_rule(
            &AssertSameBoolNullToSpecificMethod::default(),
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertSame(1, $value);\n    }\n}\n",
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertSame(1, $value);\n    }\n}\n",
        );
    }

    #[test]
    fn skips_an_unpacked_argument() {
        assert_rule(
            &AssertSameBoolNullToSpecificMethod::default(),
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertSame(null, ...$values);\n    }\n}\n",
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertSame(null, ...$values);\n    }\n}\n",
        );
    }
}
