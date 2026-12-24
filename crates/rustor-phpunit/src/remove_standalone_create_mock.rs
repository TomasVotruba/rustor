//! Drops a `$this->createMock(...)` statement whose mock is never kept - not
//! assigned, not passed on - so creating it has no effect on the test.

use std::sync::Arc;

use php_parser::ast::{ExprMethodCall, Node};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::localcallee::is_this;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect_mut, remove_statements};
use rustor_base::rule::internal::phpunit::{TestClasses, droppable_mock_arguments};

/// Removes standalone createMock() statements from test methods.
#[derive(Default)]
pub struct RemoveStandaloneCreateMock {
    class_registry: Option<Arc<Registry>>,
}

impl RemoveStandaloneCreateMock {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for RemoveStandaloneCreateMock {
    fn name(&self) -> &'static str {
        "remove-standalone-create-mock"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["createmock"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            if !test_classes.is_test_case(class) {
                return true;
            }
            for statement in class.stmts.iter_mut().flatten() {
                let Node::StmtClassMethod(method) = statement else {
                    continue;
                };
                let Some(Node::StmtStmtList(body)) = &mut method.stmt else {
                    continue;
                };
                if let Some(statements) = &mut body.stmts {
                    remove_statements(arena, statements, &mut |statement| {
                        let remove = is_standalone_create_mock(statement);
                        changed |= remove;
                        remove
                    });
                }
            }
            true
        });
        changed
    }
}

/// A method call chain whose innermost call is `$this->createMock(...)`, with
/// no argument along the chain doing anything beyond building a matcher.
fn is_standalone_create_mock(statement: &Node<'_>) -> bool {
    let Node::StmtExpression(expression) = statement else {
        return false;
    };
    let Some(Node::ExprMethodCall(call)) = &expression.expr else {
        return false;
    };
    let mut call: &ExprMethodCall<'_> = call;
    loop {
        if !droppable_mock_arguments(call.args.as_deref().unwrap_or_default()) {
            return false;
        }
        match &call.var {
            Some(Node::ExprMethodCall(inner)) => call = inner,
            _ => break,
        }
    }
    identifier_name(call.method.as_ref()) == Some("createMock") && is_this(call.var.as_ref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn removes_a_standalone_createmock() {
        assert_rule(
            &RemoveStandaloneCreateMock::default(),
            r#"<?php final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function testSomething(): void
    {
        $this->createMock('someClass');
    }
}"#,
            r#"<?php final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function testSomething(): void
    {
    }
}"#,
        );
    }

    #[test]
    fn removes_every_standalone_createmock() {
        assert_rule(
            &RemoveStandaloneCreateMock::default(),
            r#"<?php final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function testSomething(): void
    {
        $this->createMock('someClass');
        $this->createMock(Some::class);
    }
}"#,
            r#"<?php final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function testSomething(): void
    {
    }
}"#,
        );
    }

    #[test]
    fn removes_a_chain_configuring_the_standalone_mock() {
        assert_rule(
            &RemoveStandaloneCreateMock::default(),
            r#"<?php final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function testSomething(): void
    {
        $this->createMock('someClass')
            ->expects($this->once())
            ->method('some')
            ->willReturn(100);
    }
}"#,
            r#"<?php final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function testSomething(): void
    {
    }
}"#,
        );
    }

    #[test]
    fn keeps_an_assigned_mock() {
        assert_rule(
            &RemoveStandaloneCreateMock::default(),
            r#"<?php final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function testSomething(): void
    {
        $value = $this->createMock('someClass');
    }
}"#,
            r#"<?php final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function testSomething(): void
    {
        $value = $this->createMock('someClass');
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_chain_whose_argument_has_a_side_effect() {
        assert_rule(
            &RemoveStandaloneCreateMock::default(),
            r#"<?php final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function testSomething(): void
    {
        $this->createMock('someClass')->method('some')->willReturn($this->build());
    }
}"#,
            r#"<?php final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function testSomething(): void
    {
        $this->createMock('someClass')->method('some')->willReturn($this->build());
    }
}"#,
        );
    }

    #[test]
    fn keeps_createmock_outside_a_test_case() {
        assert_rule(
            &RemoveStandaloneCreateMock::default(),
            r#"<?php final class Factory
{
    public function run(): void
    {
        $this->createMock('someClass');
    }
}"#,
            r#"<?php final class Factory
{
    public function run(): void
    {
        $this->createMock('someClass');
    }
}"#,
        );
    }
}
