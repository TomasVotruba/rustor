//! Rewrites a non-identity assertContains()/assertNotContains() to
//! assertContainsEquals() and assertNotContainsEquals(), which PHPUnit 9 has in
//! place of the dropped flags.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nativetype::{Kind, LazyResolver};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::paramremove::remove_items;
use rustor_base::rule::internal::phpunit::{TestClasses, call_name, call_of, call_positional_arguments, rename_call};

/// Rewrites `$this->assertContains($needle, $items, 'message', false, false)`
/// to `$this->assertContainsEquals($needle, $items, 'message')`.
///
/// Only a call passing all five arguments with a check-for-identity flag other
/// than `true` changes, and never one whose haystack is a string.
#[derive(Default)]
pub struct SpecificAssertContainsWithoutIdentity {
    class_registry: Option<Arc<Registry>>,
}

impl SpecificAssertContainsWithoutIdentity {
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for SpecificAssertContainsWithoutIdentity {
    fn name(&self) -> &'static str {
        "specific-assert-contains-without-identity"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let calls = test_classes.calls(root);
        if calls.is_empty() {
            return false;
        }
        let mut renames: HashMap<usize, &'static str> = HashMap::new();
        {
            let resolver = LazyResolver::cached(root, context);
            inspect(root, &mut |node| {
                if !calls.contains(node) {
                    return true;
                }
                let Some(new_name) = call_name(node).and_then(new_name) else {
                    return true;
                };
                let Some(arguments) = call_positional_arguments(node).filter(|arguments| arguments.len() == 5) else {
                    return true;
                };
                let (Some(haystack), Some(identity)) = (&arguments[1].expr, &arguments[4].expr) else {
                    return true;
                };
                if resolver.kind(haystack) == Kind::String || funccall::is_constant(identity, "true") {
                    return true;
                }
                if let Some(key) = call_key(node) {
                    renames.insert(key, new_name);
                }
                true
            });
        }
        if renames.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            let Some(new_name) = call_key(node).and_then(|key| renames.get(&key)) else {
                return true;
            };
            rename_call(arena, node, new_name);
            if let Some(parts) = call_of(node) {
                remove_items(
                    arena,
                    parts.args,
                    parts.separator_tkns,
                    parts.close_parenthesis_tkn,
                    &[3, 4],
                );
            }
            true
        });
        true
    }
}

fn new_name(name: &str) -> Option<&'static str> {
    if name.eq_ignore_ascii_case("assertContains") {
        Some("assertContainsEquals")
    } else if name.eq_ignore_ascii_case("assertNotContains") {
        Some("assertNotContainsEquals")
    } else {
        None
    }
}

fn call_key(node: &Node<'_>) -> Option<usize> {
    match node {
        Node::ExprMethodCall(call) => Some(&**call as *const _ as usize),
        Node::ExprStaticCall(call) => Some(&**call as *const _ as usize),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::SpecificAssertContainsWithoutIdentity;
    use rustor_base::testing::assert_rule;

    #[test]
    fn applies() {
        let cases = [
            (
                r"<?php class SomeTest extends \PHPUnit\Framework\TestCase { function test($objects) { $this->assertContains(new \stdClass(), $objects, 'message', false, false); $this->assertNotContains(new \stdClass(), $objects, 'message', false, false); } }",
                r"<?php class SomeTest extends \PHPUnit\Framework\TestCase { function test($objects) { $this->assertContainsEquals(new \stdClass(), $objects, 'message'); $this->assertNotContainsEquals(new \stdClass(), $objects, 'message'); } }",
            ),
            (
                r"<?php class SomeTest extends \PHPUnit\Framework\TestCase { function test($objects) { $this->assertContains(new \stdClass(), $objects, 'message', false, true); } }",
                r"<?php class SomeTest extends \PHPUnit\Framework\TestCase { function test($objects) { $this->assertContains(new \stdClass(), $objects, 'message', false, true); } }",
            ),
            (
                r"<?php class SomeTest extends \PHPUnit\Framework\TestCase { function test($objects) { $this->assertContains(new \stdClass(), $objects, 'message', false); } }",
                r"<?php class SomeTest extends \PHPUnit\Framework\TestCase { function test($objects) { $this->assertContains(new \stdClass(), $objects, 'message', false); } }",
            ),
            (
                r"<?php class SomeTest extends \PHPUnit\Framework\TestCase { function test() { $this->assertContains('foo', 'foo bar', 'message', false, false); } }",
                r"<?php class SomeTest extends \PHPUnit\Framework\TestCase { function test() { $this->assertContains('foo', 'foo bar', 'message', false, false); } }",
            ),
            (
                r"<?php class SomeTest extends \PHPUnit\Framework\TestCase { function test($objects) { $this->queue()->assertContains(new \stdClass(), $objects, 'message', false, false); } }",
                r"<?php class SomeTest extends \PHPUnit\Framework\TestCase { function test($objects) { $this->queue()->assertContains(new \stdClass(), $objects, 'message', false, false); } }",
            ),
        ];
        for (source, expected) in cases {
            assert_rule(&SpecificAssertContainsWithoutIdentity::default(), source, expected);
        }
    }
}
