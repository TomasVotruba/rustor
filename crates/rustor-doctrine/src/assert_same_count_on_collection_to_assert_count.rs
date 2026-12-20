//! Turns `assertSame(5, $collection->count())` on a Doctrine Collection into `assertCount(5, $collection)`.

use std::sync::Arc;

use php_parser::ast::{ExprVariable, IntoNode, Node};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::{CollectionTypes, drops_comment};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token, set_leading_trivia};
use rustor_base::rule::internal::phpunit::{TestClasses, call_positional_arguments, rename_call};
use rustor_base::rule::internal::scope::walk;

/// Replaces an assertSame() on a Collection's count() with assertCount() on the Collection.
#[derive(Default)]
pub struct AssertSameCountOnCollectionToAssertCount {
    class_registry: Option<Arc<Registry>>,
}

impl AssertSameCountOnCollectionToAssertCount {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves Collection subtypes and test cases against project-wide data.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        AssertSameCountOnCollectionToAssertCount {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for AssertSameCountOnCollectionToAssertCount {
    fn name(&self) -> &'static str {
        "doctrine-assert-same-count-on-collection-to-assert-count"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut calls = Vec::new();
        {
            let collection_types = CollectionTypes::new(context, root, self.class_registry.as_deref());
            let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
            walk(root, &mut |node, scope| {
                let method = match node {
                    Node::ExprStaticCall(call) => call.call.as_ref(),
                    Node::ExprMethodCall(call) => {
                        let Some(Node::StmtClass(class)) = scope.class_like else {
                            return;
                        };
                        if !test_classes.is_test_case(class) {
                            return;
                        }
                        call.method.as_ref()
                    }
                    _ => return,
                };
                if !identifier_name(method).is_some_and(|name| name.eq_ignore_ascii_case("assertSame")) {
                    return;
                }
                let Some(arguments) = call_positional_arguments(node) else {
                    return;
                };
                let Some(Node::ExprMethodCall(count_call)) =
                    arguments.get(1).and_then(|argument| argument.expr.as_ref())
                else {
                    return;
                };
                if count_call.args.as_ref().is_some_and(|args| !args.is_empty())
                    || !identifier_name(count_call.method.as_ref())
                        .is_some_and(|name| name.eq_ignore_ascii_case("count"))
                {
                    return;
                }
                let Some(collection) = count_call.var.as_ref() else {
                    return;
                };
                if collection_types.collection(collection, scope).1
                    && !drops_comment(arguments[1].expr.as_ref().unwrap_or(collection), collection)
                {
                    calls.push(call_key(node));
                }
            });
        }
        if calls.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            if !calls.contains(&call_key(node)) {
                return true;
            }
            let args = match node {
                Node::ExprMethodCall(call) => call.args.as_mut(),
                Node::ExprStaticCall(call) => call.args.as_mut(),
                _ => None,
            };
            let Some(Node::Argument(argument)) = args.and_then(|args| args.get_mut(1)) else {
                return true;
            };
            let Some(count_call) = argument.expr.as_mut() else {
                return true;
            };
            let dropped_leading = leading_token(count_call);
            let dropped = std::mem::replace(count_call, ExprVariable::default().node(arena));
            let Node::ExprMethodCall(typed) = dropped else {
                return true;
            };
            let Some(mut collection) = typed.var.take() else {
                return true;
            };
            if let Some(dropped_leading) = dropped_leading {
                set_leading_trivia(arena, &mut collection, dropped_leading.free_floating);
            }
            *count_call = collection;
            rename_call(arena, node, "assertCount");
            true
        });
        true
    }
}

fn call_key(node: &Node<'_>) -> usize {
    match node {
        Node::ExprMethodCall(call) => &**call as *const _ as usize,
        Node::ExprStaticCall(call) => &**call as *const _ as usize,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::AssertSameCountOnCollectionToAssertCount;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&AssertSameCountOnCollectionToAssertCount::new(), source, expected);
    }

    #[test]
    fn turns_a_counted_collection_into_assertcount() {
        check(
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;
use PHPUnit\Framework\TestCase;

final class AssertCount extends TestCase
{
    public Collection $items;

    public function test()
    {
        $this->assertSame(10, $this->items->count());
        self::assertSame(5, $this->items->count(), 'message');
    }
}
"#,
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;
use PHPUnit\Framework\TestCase;

final class AssertCount extends TestCase
{
    public Collection $items;

    public function test()
    {
        $this->assertCount(10, $this->items);
        self::assertCount(5, $this->items, 'message');
    }
}
"#,
        );
    }

    #[test]
    fn keeps_an_array_turns_a_static_call_on_another_class() {
        check(
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;
use PHPUnit\Framework\TestCase;

final class SkipAssertCountOnSomethingElse extends TestCase
{
    public array $items;

    public Collection $collection;

    public function test()
    {
        $this->assertSame(10, $this->items->count());
        \Webmozart\Assert\Assert::assertSame(10, $this->collection->count());
    }
}
"#,
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;
use PHPUnit\Framework\TestCase;

final class SkipAssertCountOnSomethingElse extends TestCase
{
    public array $items;

    public Collection $collection;

    public function test()
    {
        $this->assertSame(10, $this->items->count());
        \Webmozart\Assert\Assert::assertCount(10, $this->collection);
    }
}
"#,
        );
    }
}
