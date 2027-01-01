//! Adds `->expects($this->atLeastOnce())` to a mock configured by `with()` alone in a test method, deprecated in
//! PHPUnit 13.0 - port of Rector's AddExpectsToWithCallRector.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{ExprMethodCall, Node, StmtClass, StmtClassMethod};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classmember::methods;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::phpunit::{
    TestClasses, inspect_local_scope, is_mock_object, is_test_method, method_statements, new_this_call,
};

const WITH_METHODS: [&str; 5] = [
    "with",
    "withAnyParameters",
    "withParameterSetsInOrder",
    "withParameterSetsInAnyOrder",
    "withParameterSetsInPartialOrder",
];

/// Turns `$mock->method('some')->with(1)` into `$mock->expects($this->atLeastOnce())->method('some')->with(1)`.
#[derive(Default)]
pub struct AddExpectsToWithCall {
    class_registry: Option<Arc<Registry>>,
}

impl AddExpectsToWithCall {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for AddExpectsToWithCall {
    fn name(&self) -> &'static str {
        "add-expects-to-with-call"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["with"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let mut calls = HashSet::new();
        test_classes.each(root, &mut |class| {
            for method in methods(class) {
                // a mock from setUp() or a helper method might not be called in every test
                if is_test_method(method) && !has_name(method.name.as_ref(), "setUp") {
                    collect_calls(class, method, &mut calls);
                }
            }
        });
        if calls.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            if let Node::ExprMethodCall(call) = node
                && calls.contains(&call_key(call))
            {
                let matcher = new_this_call(context.arena, "atLeastOnce", Vec::new());
                let mut expects = new_this_call(context.arena, "expects", vec![matcher]);
                if let Node::ExprMethodCall(expects) = &mut expects {
                    expects.var = call.var.take();
                }
                call.var = Some(expects);
            }
            true
        });
        true
    }
}

/// Collects the `method()` calls on a mock that `with()` follows and no `expects()` precedes.
fn collect_calls(class: &StmtClass<'_>, method: &StmtClassMethod<'_>, calls: &mut HashSet<usize>) {
    inspect_local_scope(method_statements(method), &mut |node| {
        let Node::ExprMethodCall(call) = node else {
            return;
        };
        if !WITH_METHODS.iter().any(|name| has_name(call.method.as_ref(), name)) {
            return;
        }
        let mut topmost = call;
        while let Some(Node::ExprMethodCall(inner)) = &topmost.var {
            topmost = inner;
        }
        if has_name(topmost.method.as_ref(), "method")
            && topmost
                .var
                .as_ref()
                .is_some_and(|receiver| is_mock_object(receiver, method, class))
        {
            calls.insert(call_key(topmost));
        }
    });
}

fn call_key(call: &ExprMethodCall<'_>) -> usize {
    call as *const ExprMethodCall<'_> as usize
}

fn has_name(node: Option<&Node<'_>>, expected: &str) -> bool {
    identifier_name(node).is_some_and(|name| name.eq_ignore_ascii_case(expected))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn in_test_case(members: &str) -> String {
        format!(
            "<?php\n\nuse PHPUnit\\Framework\\MockObject\\MockObject;\nuse PHPUnit\\Framework\\TestCase;\n\nfinal class SomeTest extends TestCase\n{{\n{members}\n}}\n"
        )
    }

    fn assert_changed(before: &str, after: &str) {
        assert_rule(
            &AddExpectsToWithCall::default(),
            &in_test_case(before),
            &in_test_case(after),
        );
    }

    fn assert_unchanged(members: &str) {
        assert_changed(members, members);
    }

    #[test]
    fn adds_expects_to_a_variable() {
        assert_changed(
            r#"    public function test(): void
    {
        $mock = $this->createMock(\stdClass::class);
        $mock->method('some')->with(100)->willReturn(200);
        $mock->method('withoutArguments')->willReturn(200);
        $mock
            ->method('other')
            ->with(100);
    }"#,
            r#"    public function test(): void
    {
        $mock = $this->createMock(\stdClass::class);
        $mock->expects($this->atLeastOnce())->method('some')->with(100)->willReturn(200);
        $mock->method('withoutArguments')->willReturn(200);
        $mock->expects($this->atLeastOnce())
            ->method('other')
            ->with(100);
    }"#,
        );
    }

    #[test]
    fn adds_expects_to_a_property() {
        assert_changed(
            r#"    private \stdClass&MockObject $mock;

    public function test(): void
    {
        $this->mock->method('some')->withParameterSetsInOrder([1], [2]);
    }"#,
            r#"    private \stdClass&MockObject $mock;

    public function test(): void
    {
        $this->mock->expects($this->atLeastOnce())->method('some')->withParameterSetsInOrder([1], [2]);
    }"#,
        );
    }

    #[test]
    fn skips_set_up_helpers_closures_and_stubs() {
        assert_unchanged(
            r#"    private MockObject $mock;

    protected function setUp(): void
    {
        $this->mock->method('some')->with(100);
    }

    private function helper(): void
    {
        $this->mock->method('some')->with(100);
    }

    public function test(): void
    {
        $stub = $this->createStub(\stdClass::class);
        $stub->method('some')->with(100);

        $callback = function (): void {
            $this->mock->method('some')->with(100);
        };
    }"#,
        );
    }

    #[test]
    fn skips_a_mock_with_expects() {
        assert_unchanged(
            r#"    public function test(): void
    {
        $mock = $this->createMock(\stdClass::class);
        $mock->expects($this->once())->method('some')->with(100);
    }"#,
        );
    }
}
