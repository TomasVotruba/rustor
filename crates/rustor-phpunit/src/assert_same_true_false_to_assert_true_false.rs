//! Turns `$this->assertSame(true, $value)` into `$this->assertTrue($value)`,
//! and the same for `false`. Rector also rewrites assertNotSame() this way,
//! which inverts the assertion, so that form is left alone.

use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::boolexpr::{is_false, is_true};
use rustor_base::rule::internal::phpunit::TestClasses;

/// Replaces assertSame() against a bool literal.
#[derive(Default)]
pub struct AssertSameTrueFalseToAssertTrueFalse {
    class_registry: Option<Arc<Registry>>,
}

impl AssertSameTrueFalseToAssertTrueFalse {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for AssertSameTrueFalseToAssertTrueFalse {
    fn name(&self) -> &'static str {
        "assert-same-true-false-to-assert-true-false"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["assertsame"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        test_classes.inspect_assert_calls(context.arena, root, &mut |call| {
            if !call.is_name(&["assertSame"]) {
                return;
            }
            let Some(arguments) = call.arguments() else {
                return;
            };
            if arguments.len() < 2 {
                return;
            }
            let method = if is_true(arguments[0]) {
                "assertTrue"
            } else if is_false(arguments[0]) {
                "assertFalse"
            } else {
                return;
            };
            if call.set_arguments_with(|mut expressions| {
                expressions.remove(0);
                expressions
            }) {
                call.rename(method);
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
    fn turns_assertsame_true_into_asserttrue() {
        assert_rule(
            &AssertSameTrueFalseToAssertTrueFalse::default(),
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertSame(true, $value);\n    }\n}\n",
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertTrue($value);\n    }\n}\n",
        );
    }

    #[test]
    fn turns_assertsame_false_into_assertfalse() {
        assert_rule(
            &AssertSameTrueFalseToAssertTrueFalse::default(),
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertSame(false, $value, 'message');\n    }\n}\n",
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertFalse($value, 'message');\n    }\n}\n",
        );
    }

    #[test]
    fn skips_assertnotsame_whose_meaning_would_flip() {
        assert_rule(
            &AssertSameTrueFalseToAssertTrueFalse::default(),
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertNotSame(true, $value);\n    }\n}\n",
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertNotSame(true, $value);\n    }\n}\n",
        );
    }

    #[test]
    fn skips_an_asserttrue_already() {
        assert_rule(
            &AssertSameTrueFalseToAssertTrueFalse::default(),
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertTrue($value);\n    }\n}\n",
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertTrue($value);\n    }\n}\n",
        );
    }
}
