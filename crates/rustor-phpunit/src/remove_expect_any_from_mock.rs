//! Drops the no-op `->expects($this->any())` from a mock's
//! `$mock->expects($this->any())->method('name')` chain, as
//! `$mock->method('name')` sets up the same stub.
//!
//! Only a call chained straight into `->method()` is dropped, so the mock and
//! the invocation builder never trade places anywhere else.
//!
//! A chain with a `with*()` call stays, unlike in Rector: PHPUnit deprecated `with*()` without `expects()`.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::positional_arguments;
use rustor_base::rule::internal::classscope;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::replace_with_parent;
use rustor_base::rule::internal::phpunit::TestClasses;

/// Removes expects($this->any()) from mock chains.
#[derive(Default)]
pub struct RemoveExpectAnyFromMock {
    class_registry: Option<Arc<Registry>>,
}

impl RemoveExpectAnyFromMock {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for RemoveExpectAnyFromMock {
    fn name(&self) -> &'static str {
        "remove-expect-any-from-mock"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["expects"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, _context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let mut removed = HashSet::new();
        let mut kept = HashSet::new();
        classscope::walk(root, &mut |node, scope| {
            let Node::ExprMethodCall(call) = node else {
                return true;
            };
            if identifier_name(call.method.as_ref()).is_some_and(is_argument_matcher) {
                let mut var = call.var.as_ref();
                while let Some(chained @ Node::ExprMethodCall(inner)) = var {
                    kept.insert(method_call_key(chained));
                    var = inner.var.as_ref();
                }
            }
            if !test_classes.in_test_case(scope) || identifier_name(call.method.as_ref()) != Some("expects") {
                return true;
            }
            let Some(arguments) = positional_arguments(call.args.as_deref().unwrap_or_default()) else {
                return true;
            };
            let [argument] = arguments.as_slice() else {
                return true;
            };
            let Some(expr) = &argument.expr else {
                return true;
            };
            if test_classes.call_name(expr, true) == Some("any")
                && let Node::ExprMethodCall(any_call) = expr
                && any_call.args.as_deref().unwrap_or_default().is_empty()
            {
                removed.insert(method_call_key(node));
            }
            true
        });
        removed.retain(|key| !kept.contains(key));
        if removed.is_empty() {
            return false;
        }
        let mut changed = false;
        replace_with_parent(
            root,
            &mut |child, parent| {
                let Node::ExprMethodCall(chained) = parent else {
                    return false;
                };
                removed.contains(&method_call_key(child))
                    && chained.var.as_ref().map(method_call_key) == Some(method_call_key(child))
                    && identifier_name(chained.method.as_ref()) == Some("method")
            },
            &mut |child| {
                let replacement = match child {
                    Node::ExprMethodCall(call) => call.var.take(),
                    _ => None,
                };
                changed |= replacement.is_some();
                replacement
            },
        );
        changed
    }
}

/// Tells whether a method is `with()`, `withAnyParameters()` or a sibling of them.
fn is_argument_matcher(name: &str) -> bool {
    name.get(..4).is_some_and(|start| start.eq_ignore_ascii_case("with"))
}

fn method_call_key(node: &Node<'_>) -> Option<usize> {
    match node {
        Node::ExprMethodCall(call) => Some(&**call as *const _ as usize),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::RemoveExpectAnyFromMock;
    use rustor_base::testing::assert_rule;

    const TEMPLATE: &str = "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test()\n    {\n        BODY\n    }\n}\n";

    #[test]
    fn applies() {
        let cases = [
            (
                "$translator->expects($this->any())\n            ->method('trans')\n            ->willReturn('translated');",
                "$translator\n            ->method('trans')\n            ->willReturn('translated');",
            ),
            (
                "$translator->expects($this->once())\n            ->method('trans');",
                "$translator->expects($this->once())\n            ->method('trans');",
            ),
            (
                "$translator->expects($this->any());",
                "$translator->expects($this->any());",
            ),
            (
                "$builder = $translator->expects($this->any());",
                "$builder = $translator->expects($this->any());",
            ),
            (
                "$manager->expects($this->any())->method('contains')->with($relation)->willReturn(false);",
                "$manager->expects($this->any())->method('contains')->with($relation)->willReturn(false);",
            ),
            (
                "$manager->expects($this->any())->method('contains')->willReturn(false)->withAnyParameters();",
                "$manager->expects($this->any())->method('contains')->willReturn(false)->withAnyParameters();",
            ),
            (
                "$manager->expects($this->any())->method('get')->willReturn($this->create()->with('a'));",
                "$manager->method('get')->willReturn($this->create()->with('a'));",
            ),
        ];
        for (body, expected) in cases {
            assert_rule(
                &RemoveExpectAnyFromMock::default(),
                &TEMPLATE.replacen("BODY", body, 1),
                &TEMPLATE.replacen("BODY", expected, 1),
            );
        }
    }

    #[test]
    fn skips_non_test_class() {
        let source = TEMPLATE.replacen(" extends \\PHPUnit\\Framework\\TestCase", "", 1).replacen(
            "BODY",
            "$translator->expects($this->any())\n            ->method('trans')\n            ->willReturn('translated');",
            1,
        );
        assert_rule(&RemoveExpectAnyFromMock::default(), &source, &source);
    }
}
