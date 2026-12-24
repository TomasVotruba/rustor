//! Adds `declare(strict_types=1);` to a PHPUnit test file. Unlike
//! safe-declare-strict-types it does not prove the file behaves the same: a
//! test that breaks under strict types fails loudly in the test run.

use std::sync::Arc;

use php_parser::ast::{Node, Root, StmtClass};
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::inspect;
use rustor_base::rule::internal::phpunit::TestClasses;
use rustor_base::rule::internal::strictdeclare;

/// Adds the strict types declaration to a file whose first class extends a
/// PHPUnit test case. A file with any declare(), inline HTML or
/// __halt_compiler() is left alone.
#[derive(Default)]
pub struct DeclareStrictTypesTests {
    pub php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
}

impl DeclareStrictTypesTests {
    pub const fn new(php_version: Option<Version>) -> Self {
        Self {
            php_version,
            class_registry: None,
        }
    }

    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for DeclareStrictTypesTests {
    fn name(&self) -> &'static str {
        "declare-strict-types-tests"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let Node::Root(file) = root else {
            return false;
        };
        if file.stmts.as_ref().is_none_or(|statements| statements.is_empty()) || !is_test_file(file, &test_classes) {
            return false;
        }
        strictdeclare::add(context.arena, file, true)
    }
}

/// Whether the file's first named class extends a test case and nothing in
/// the file rules a leading declaration out.
fn is_test_file(file: &Root<'_>, test_classes: &TestClasses) -> bool {
    let mut blocked = false;
    let mut first_class: Option<&StmtClass<'_>> = None;
    for statement in file.stmts.iter().flatten() {
        inspect(statement, &mut |node| {
            match node {
                Node::StmtInlineHtml(_) | Node::StmtHaltCompiler(_) | Node::StmtDeclare(_) => blocked = true,
                Node::StmtClass(class) if first_class.is_none() && class.name.is_some() => first_class = Some(class),
                _ => {}
            }
            !blocked
        });
        if blocked {
            return false;
        }
    }
    first_class.is_some_and(|class| test_classes.is_test_case(class))
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DeclareStrictTypesTests;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        let rule = DeclareStrictTypesTests {
            php_version: Some(Version::new(8, 3)),
            ..Default::default()
        };
        assert_rule(&rule, source, expected);
    }

    #[test]
    fn adds_strict_types_to_a_test_file() {
        check(
            "<?php\n\nnamespace App\\Tests;\n\nuse PHPUnit\\Framework\\TestCase;\n\nfinal class SomeTestWithoutStrict extends TestCase\n{\n    public function test()\n    {\n    }\n}",
            "<?php\n\ndeclare(strict_types=1);\n\nnamespace App\\Tests;\n\nuse PHPUnit\\Framework\\TestCase;\n\nfinal class SomeTestWithoutStrict extends TestCase\n{\n    public function test()\n    {\n    }\n}",
        );
    }

    #[test]
    fn adds_strict_types_without_a_namespace() {
        check(
            "<?php\n\n/**\n * @no-named-arguments\n */\nclass WithoutNamespaceTest extends \\PHPUnit\\Framework\\TestCase\n{\n}",
            "<?php\n\ndeclare(strict_types=1);\n\n/**\n * @no-named-arguments\n */\nclass WithoutNamespaceTest extends \\PHPUnit\\Framework\\TestCase\n{\n}",
        );
    }

    #[test]
    fn skips_a_file_that_is_not_a_test() {
        check(
            "<?php\n\nnamespace App;\n\nfinal class SkipNoTest\n{\n}",
            "<?php\n\nnamespace App;\n\nfinal class SkipNoTest\n{\n}",
        );
    }

    #[test]
    fn skips_a_file_that_declares_already() {
        check(
            "<?php\n\ndeclare(strict_types=0);\n\nfinal class SomeTest extends TestCase\n{\n}",
            "<?php\n\ndeclare(strict_types=0);\n\nfinal class SomeTest extends TestCase\n{\n}",
        );
    }

    #[test]
    fn keeps_the_closing_tag_outside_a_namespace() {
        check(
            "<?php\n\nclass WithoutNamespaceTest extends \\PHPUnit\\Framework\\TestCase\n{\n}\n\n?>",
            "<?php\n\ndeclare(strict_types=1);\n\nclass WithoutNamespaceTest extends \\PHPUnit\\Framework\\TestCase\n{\n}\n\n?>",
        );
    }

    #[test]
    fn drops_the_closing_tag_after_a_namespace() {
        check(
            "<?php\n\nnamespace App\\Tests;\n\nclass SomeTest extends \\PHPUnit\\Framework\\TestCase\n{\n}\n\n?>",
            "<?php\n\ndeclare(strict_types=1);\n\nnamespace App\\Tests;\n\nclass SomeTest extends \\PHPUnit\\Framework\\TestCase\n{\n}\n",
        );
    }
}
