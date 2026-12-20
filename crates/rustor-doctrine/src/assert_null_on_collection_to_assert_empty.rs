//! Turns `assertNull()` on a Doctrine Collection, which is never null, into `assertEmpty()`.

use std::sync::Arc;

use php_parser::ast::{ExprMethodCall, Node};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::CollectionTypes;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::phpunit::{
    TestClasses, call_name, call_positional_arguments, is_test_case_call, rename_call,
};
use rustor_base::rule::internal::scope::walk;

/// Renames `$this->assertNull($collection)` in a test case to `$this->assertEmpty($collection)`.
#[derive(Default)]
pub struct AssertNullOnCollectionToAssertEmpty {
    class_registry: Option<Arc<Registry>>,
}

impl AssertNullOnCollectionToAssertEmpty {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves Collection subtypes and test cases against project-wide data.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        AssertNullOnCollectionToAssertEmpty {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for AssertNullOnCollectionToAssertEmpty {
    fn name(&self) -> &'static str {
        "doctrine-assert-null-on-collection-to-assert-empty"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut calls = Vec::new();
        {
            let collection_types = CollectionTypes::new(context, root, self.class_registry.as_deref());
            let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
            walk(root, &mut |node, scope| {
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                let Some(Node::StmtClass(class)) = scope.class_like else {
                    return;
                };
                if !test_classes.is_test_case(class)
                    || !is_test_case_call(node, true)
                    || !call_name(node).is_some_and(|name| name.eq_ignore_ascii_case("assertNull"))
                {
                    return;
                }
                let Some(arguments) = call_positional_arguments(node) else {
                    return;
                };
                if arguments
                    .first()
                    .and_then(|argument| argument.expr.as_ref())
                    .is_some_and(|expr| collection_types.collection(expr, scope).1)
                {
                    calls.push(&**call as *const ExprMethodCall<'_> as usize);
                }
            });
        }
        if calls.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            if let Node::ExprMethodCall(call) = node
                && calls.contains(&(&**call as *const ExprMethodCall<'_> as usize))
            {
                rename_call(arena, node, "assertEmpty");
            }
            true
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::AssertNullOnCollectionToAssertEmpty;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&AssertNullOnCollectionToAssertEmpty::new(), source, expected);
    }

    #[test]
    fn renames_assertnull_on_a_collection() {
        check(
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;
use PHPUnit\Framework\TestCase;

final class AssertNullOnCollection extends TestCase
{
    public Collection $items;

    public function test()
    {
        $this->assertNull($this->items);
    }
}
"#,
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;
use PHPUnit\Framework\TestCase;

final class AssertNullOnCollection extends TestCase
{
    public Collection $items;

    public function test()
    {
        $this->assertEmpty($this->items);
    }
}
"#,
        );
    }

    #[test]
    fn keeps_anything_else_and_calls_outside_a_test_case() {
        check(
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;
use PHPUnit\Framework\TestCase;

final class SkipAssertNullOnAnythingElse extends TestCase
{
    public $items;

    public function test()
    {
        $this->assertNull($this->items);
    }
}

final class NoTestCase
{
    public Collection $items;

    public function test()
    {
        $this->assertNull($this->items);
    }
}
"#,
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;
use PHPUnit\Framework\TestCase;

final class SkipAssertNullOnAnythingElse extends TestCase
{
    public $items;

    public function test()
    {
        $this->assertNull($this->items);
    }
}

final class NoTestCase
{
    public Collection $items;

    public function test()
    {
        $this->assertNull($this->items);
    }
}
"#,
        );
    }
}
