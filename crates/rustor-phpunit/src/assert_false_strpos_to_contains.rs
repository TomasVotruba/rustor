//! Turns `$this->assertNotFalse(strpos($haystack, $needle))` into
//! `$this->assertStringContainsString($needle, $haystack)`, and assertFalse()
//! into assertStringNotContainsString(). stripos() takes the IgnoringCase
//! variants.

use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::phpunit::{TestClasses, movable};

/// Replaces strpos() assertions with assertStringContainsString().
#[derive(Default)]
pub struct AssertFalseStrposToContains {
    class_registry: Option<Arc<Registry>>,
}

impl AssertFalseStrposToContains {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for AssertFalseStrposToContains {
    fn name(&self) -> &'static str {
        "assert-false-strpos-to-contains"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["strpos", "stripos"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        test_classes.inspect_assert_calls(context.arena, root, &mut |call| {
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
                changed = true;
                call.rename(&format!("{method}{suffix}"));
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
    fn turns_assertnotfalse_strpos_into_assertstringcontainsstring() {
        assert_rule(
            &AssertFalseStrposToContains::default(),
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertNotFalse(strpos($node, 'foo'));\n    }\n}\n",
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertStringContainsString('foo', $node);\n    }\n}\n",
        );
    }

    #[test]
    fn maps_stripos_to_the_case_insensitive_assertion() {
        assert_rule(
            &AssertFalseStrposToContains::default(),
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertFalse(stripos($node, 'foo'), 'message');\n    }\n}\n",
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertStringNotContainsStringIgnoringCase('foo', $node, 'message');\n    }\n}\n",
        );
    }

    #[test]
    fn skips_strpos_with_an_offset() {
        assert_rule(
            &AssertFalseStrposToContains::default(),
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertFalse(strpos($node, 'foo', 2));\n    }\n}\n",
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertFalse(strpos($node, 'foo', 2));\n    }\n}\n",
        );
    }

    #[test]
    fn skips_a_method_call() {
        assert_rule(
            &AssertFalseStrposToContains::default(),
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        self::assertFalse($someObject->someMethod());\n    }\n}\n",
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        self::assertFalse($someObject->someMethod());\n    }\n}\n",
        );
    }
}
