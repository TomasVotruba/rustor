//! Removes a test case constructor, which PHPUnit 12 forbids by making
//! TestCase::__construct() final.

use std::sync::Arc;

use php_parser::ast::{Node, StmtClassMethod};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{identifier_name, name_text};
use rustor_base::rule::internal::nodewalk::{inspect_mut, remove_statements};
use rustor_base::rule::internal::phpunit::{TestClasses, call_name};

/// Drops the `__construct()` of a test case. Unlike Rector, it only drops a
/// constructor whose body does nothing beyond calling the parent one.
#[derive(Default)]
pub struct RemoveOverrideFinalConstructTestCase {
    class_registry: Option<Arc<Registry>>,
}

impl RemoveOverrideFinalConstructTestCase {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for RemoveOverrideFinalConstructTestCase {
    fn name(&self) -> &'static str {
        "remove-override-final-construct-test-case"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClass(class) = node
                && test_classes.is_test_case(class)
                && let Some(statements) = &mut class.stmts
                && statements.iter().any(is_removable_statement)
            {
                changed = true;
                remove_statements(arena, statements, &mut |statement| is_removable_statement(statement));
            }
            true
        });
        changed
    }
}

fn is_removable_statement(statement: &Node<'_>) -> bool {
    matches!(statement, Node::StmtClassMethod(method) if is_removable_constructor(method))
}

fn is_removable_constructor(method: &StmtClassMethod<'_>) -> bool {
    if !identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("__construct")) {
        return false;
    }
    let promoted = method.params.iter().flatten().any(|parameter| {
        matches!(parameter, Node::Parameter(parameter) if parameter.modifiers.as_ref().is_some_and(|m| !m.is_empty()))
    });
    if promoted {
        return false;
    }
    let Some(Node::StmtStmtList(body)) = &method.stmt else {
        return false;
    };
    body.stmts.iter().flatten().all(is_parent_construct_call)
}

fn is_parent_construct_call(statement: &Node<'_>) -> bool {
    let Node::StmtExpression(expression) = statement else {
        return false;
    };
    let Some(call @ Node::ExprStaticCall(static_call)) = &expression.expr else {
        return false;
    };
    if !static_call
        .class
        .as_ref()
        .is_some_and(|class| name_text(class).eq_ignore_ascii_case("parent"))
    {
        return false;
    }
    call_name(call).is_some_and(|name| name.eq_ignore_ascii_case("__construct"))
}

#[cfg(test)]
mod tests {
    use super::RemoveOverrideFinalConstructTestCase;
    use rustor_base::testing::assert_rule;

    #[test]
    fn removes_a_constructor_calling_the_parent_one() {
        assert_rule(
            &RemoveOverrideFinalConstructTestCase::default(),
            r"<?php

use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    public function __construct()
    {
        parent::__construct(static::class);
    }
}
",
            r"<?php

use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
}
",
        );
    }

    #[test]
    fn keeps_the_methods_after_a_removed_constructor() {
        assert_rule(
            &RemoveOverrideFinalConstructTestCase::default(),
            r"<?php

final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function __construct()
    {
    }

    public function testSome(): void
    {
    }
}
",
            r"<?php

final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function testSome(): void
    {
    }
}
",
        );
    }

    #[test]
    fn skips_a_constructor_that_initializes_state() {
        let source = r"<?php

final class SomeTest extends \PHPUnit\Framework\TestCase
{
    private $items;

    public function __construct()
    {
        parent::__construct();
        $this->items = [];
    }
}
";
        assert_rule(&RemoveOverrideFinalConstructTestCase::default(), source, source);
    }

    #[test]
    fn skips_a_constructor_with_a_promoted_property() {
        let source = r"<?php final class SomeTest extends \PHPUnit\Framework\TestCase { public function __construct(private int $count = 1) {} }";
        assert_rule(&RemoveOverrideFinalConstructTestCase::default(), source, source);
    }

    #[test]
    fn skips_a_class_that_is_no_test_case() {
        let source = r"<?php final class Service { public function __construct() {} }";
        assert_rule(&RemoveOverrideFinalConstructTestCase::default(), source, source);
    }
}
