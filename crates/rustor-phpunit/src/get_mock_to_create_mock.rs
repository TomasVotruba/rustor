//! Turns the removed `getMock()` and `getMockWithoutInvokingTheOriginalConstructor()`
//! of a PHPUnit test case into `createMock()`, keeping only the class argument.
//! A test case declaring its own `getMock()` is left alone.

use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::localcallee;
use rustor_base::rule::internal::phpunit::{TestClasses, call_of, inspect_body_mut, is_own_call, rename_call};

const OLD_NAMES: [&str; 2] = ["getMock", "getMockWithoutInvokingTheOriginalConstructor"];

/// Renames getMock() calls of a test case to createMock().
#[derive(Default)]
pub struct GetMockToCreateMock {
    class_registry: Option<Arc<Registry>>,
}

impl GetMockToCreateMock {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for GetMockToCreateMock {
    fn name(&self) -> &'static str {
        "get-mock-to-create-mock"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let arena = context.arena;
        let mut changed = false;
        test_classes.each_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return;
            };
            if OLD_NAMES.iter().any(|name| localcallee::method(class, name).is_some()) {
                return;
            }
            inspect_body_mut(class, &mut |node| {
                if !is_own_call(node, &OLD_NAMES) {
                    return true;
                }
                changed = true;
                if let Some(parts) = call_of(node)
                    && parts.args.as_ref().is_some_and(|arguments| arguments.len() > 1)
                {
                    if let Some(arguments) = parts.args.as_mut() {
                        arguments.truncate(1);
                    }
                    *parts.separator_tkns = None;
                }
                rename_call(arena, node, "createMock");
                true
            });
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::GetMockToCreateMock;
    use rustor_base::testing::assert_rule;

    #[test]
    fn renames_getmock_on_this() {
        assert_rule(
            &GetMockToCreateMock::default(),
            "<?php\nfinal class MyGetMockTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test()\n    {\n        $firstMock = $this->getMock('SomeClass');\n    }\n}",
            "<?php\nfinal class MyGetMockTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test()\n    {\n        $firstMock = $this->createMock('SomeClass');\n    }\n}",
        );
    }

    #[test]
    fn keeps_only_the_class_argument() {
        assert_rule(
            &GetMockToCreateMock::default(),
            "<?php\nfinal class GetMockMultiTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test()\n    {\n        $firstMock = $this->getMock('LDUser', [], [], '', false);\n    }\n}",
            "<?php\nfinal class GetMockMultiTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test()\n    {\n        $firstMock = $this->createMock('LDUser');\n    }\n}",
        );
    }

    #[test]
    fn renames_a_static_call() {
        assert_rule(
            &GetMockToCreateMock::default(),
            "<?php\nfinal class StaticCallTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test()\n    {\n        $firstMock = self::getMock('SomeClass');\n    }\n}",
            "<?php\nfinal class StaticCallTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test()\n    {\n        $firstMock = self::createMock('SomeClass');\n    }\n}",
        );
    }

    #[test]
    fn skips_getmock_on_another_object() {
        let source = "<?php\nfinal class SkipExceptionGetMock extends TestCase\n{\n    public function test(SomeException $exception)\n    {\n        $failedMock = $exception->getMock();\n        $secondMock = $this->buildMock()->getMock();\n    }\n}";
        assert_rule(&GetMockToCreateMock::default(), source, source);
    }

    #[test]
    fn skips_a_test_case_declaring_its_own_getmock() {
        let source = "<?php\nfinal class SkipPrivateGetMock extends TestCase\n{\n    public function test()\n    {\n        $firstMock = $this->getMock('some_class');\n    }\n\n    private function getMock(string $className)\n    {\n    }\n}";
        assert_rule(&GetMockToCreateMock::default(), source, source);
    }

    #[test]
    fn skips_a_class_that_is_no_test_case() {
        let source = "<?php\nfinal class Factory\n{\n    public function create()\n    {\n        return $this->getMock('SomeClass');\n    }\n}";
        assert_rule(&GetMockToCreateMock::default(), source, source);
    }
}
