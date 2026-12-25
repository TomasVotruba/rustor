//! Renames assertContains()/assertNotContains() on a string haystack to the
//! assertStringContainsString() family PHPUnit 7.5 added for strings.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Node, StmtClass};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classscope;
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::flow::Kind;
use rustor_base::rule::internal::localcallee::{self, is_this};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::phpunit::{TestClasses, call_name, call_positional_arguments, rename_call};
use rustor_base::rule::internal::types::Types;

const NEW_NAMES: [(&str, &str); 2] = [
    ("assertcontains", "assertStringContainsString"),
    ("assertnotcontains", "assertStringNotContainsString"),
];

/// Rewrites `$this->assertContains('foo', 'foo bar')` to
/// `$this->assertStringContainsString('foo', 'foo bar')`.
///
/// The haystack must provably be a string, once null and false are set aside:
/// a string expression, a string parameter, or a call to a method of the test
/// class whose return type or `@return` tag is only string, null and false.
#[derive(Default)]
pub struct SpecificAssertContains {
    class_registry: Option<Arc<Registry>>,
}

impl SpecificAssertContains {
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for SpecificAssertContains {
    fn name(&self) -> &'static str {
        "specific-assert-contains"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let renames = collect_renames(root, context, &test_classes);
        if renames.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Some(new_name) = renames.get(&(&*node as *const Node<'a> as usize)) {
                rename_call(arena, node, new_name);
                changed = true;
            }
            true
        });
        changed
    }
}

/// The calls to rename, by the address of their slot, with their new names.
fn collect_renames<'a>(
    root: &Node<'a>,
    context: &FileContext<'a>,
    test_classes: &TestClasses,
) -> HashMap<usize, &'static str> {
    let mut renames = HashMap::new();
    let calls = test_classes.calls(root);
    if calls.is_empty() {
        return renames;
    }
    let resolver = context.file_object_types(root);
    classscope::walk(root, &mut |node, scope| {
        if !calls.contains(node) {
            return true;
        }
        let Some(name) = call_name(node) else {
            return true;
        };
        let Some((_, new_name)) = NEW_NAMES.iter().find(|(old, _)| name.eq_ignore_ascii_case(old)) else {
            return true;
        };
        let Some(arguments) = call_positional_arguments(node) else {
            return true;
        };
        if arguments.len() < 2 {
            return true;
        }
        if arguments[1]
            .expr
            .as_ref()
            .is_some_and(|expr| is_string(expr, &resolver, scope.class))
        {
            renames.insert(node as *const Node<'_> as usize, *new_name);
        }
        true
    });
    renames
}

fn is_string(expr: &Node<'_>, resolver: &Types<'_>, class: Option<&StmtClass<'_>>) -> bool {
    if resolver.kind(expr) == Kind::String || resolver.nullable_kind(expr) == Kind::String {
        return true;
    }
    let Node::ExprMethodCall(call) = expr else {
        return false;
    };
    let Some(class) = class else {
        return false;
    };
    if !is_this(call.var.as_ref()) {
        return false;
    }
    let Some(method) = call_name(expr).and_then(|name| localcallee::method(class, name)) else {
        return false;
    };
    if let Some(return_type) = &method.return_type {
        return is_string_type(&docblock::type_to_string(return_type));
    }
    let Some((_, comment)) = docblock::doc_comment(docblock::method_leading_token(method)) else {
        return false;
    };
    docblock::parse(comment)
        .return_tag
        .is_some_and(|tag| is_string_type(&tag.r#type))
}

/// Whether a type is made of string, with null and false at most.
fn is_string_type(type_text: &str) -> bool {
    let mut has_string = false;
    for member in docblock::canonical_type(type_text).split('|') {
        match member.to_lowercase().as_str() {
            "string" => has_string = true,
            "null" | "false" => {}
            _ => return false,
        }
    }
    has_string
}

#[cfg(test)]
mod tests {
    use super::SpecificAssertContains;
    use rustor_base::testing::assert_rule;

    #[test]
    fn renames_calls_on_a_string_literal() {
        assert_rule(
            &SpecificAssertContains::default(),
            r"<?php class SomeTest extends \PHPUnit\Framework\TestCase { function test() { $this->assertContains('foo', 'foo bar'); self::assertNotContains('foo', 'foo bar'); } }",
            r"<?php class SomeTest extends \PHPUnit\Framework\TestCase { function test() { $this->assertStringContainsString('foo', 'foo bar'); self::assertStringNotContainsString('foo', 'foo bar'); } }",
        );
    }

    #[test]
    fn renames_a_call_on_a_nullable_string_method() {
        assert_rule(
            &SpecificAssertContains::default(),
            r"<?php class SomeTest extends \PHPUnit\Framework\TestCase { function test() { $this->assertContains('foo', $this->get()); } function get(): ?string { return null; } }",
            r"<?php class SomeTest extends \PHPUnit\Framework\TestCase { function test() { $this->assertStringContainsString('foo', $this->get()); } function get(): ?string { return null; } }",
        );
    }

    #[test]
    fn renames_a_call_on_a_method_documented_as_string_or_false() {
        assert_rule(
            &SpecificAssertContains::default(),
            r"<?php class SomeTest extends \PHPUnit\Framework\TestCase { function test() { $this->assertContains('foo', $this->get()); } /** @return false|string */ function get() { return false; } }",
            r"<?php class SomeTest extends \PHPUnit\Framework\TestCase { function test() { $this->assertStringContainsString('foo', $this->get()); } /** @return false|string */ function get() { return false; } }",
        );
    }

    #[test]
    fn renames_a_static_assert_call() {
        assert_rule(
            &SpecificAssertContains::default(),
            r"<?php use PHPUnit\Framework\Assert; Assert::assertContains('foo', 'foo bar');",
            r"<?php use PHPUnit\Framework\Assert; Assert::assertStringContainsString('foo', 'foo bar');",
        );
    }

    #[test]
    fn leaves_an_array_parameter_untouched() {
        let source = r"<?php class SomeTest extends \PHPUnit\Framework\TestCase { function test(array $items) { $this->assertContains('foo', $items); } }";
        assert_rule(&SpecificAssertContains::default(), source, source);
    }

    #[test]
    fn leaves_a_possible_array_untouched() {
        let source = r"<?php class SomeTest extends \PHPUnit\Framework\TestCase { function test() { $this->assertContains('foo', $this->get()); } function get(): array|string { return []; } }";
        assert_rule(&SpecificAssertContains::default(), source, source);
    }

    #[test]
    fn leaves_a_class_that_is_not_a_test_case_untouched() {
        let source = r"<?php class Some { function test() { $this->assertContains('foo', 'foo bar'); } }";
        assert_rule(&SpecificAssertContains::default(), source, source);
    }
}
