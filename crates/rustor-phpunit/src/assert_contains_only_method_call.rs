//! Replaces PHPUnit's assertContainsOnly() with the type-specific
//! assertContainsOnly*() methods PHPUnit 11.5 added.

use std::sync::Arc;

use php_parser::ast::{Arena, Node};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg;
use rustor_base::rule::internal::classscope::{self, Kind};
use rustor_base::rule::internal::phpunit::{
    TestClasses, argument, argument_mut, call_name, call_of, constant_name, is_test_case_call, rename_call,
    wrap_arguments,
};

const TYPE_TO_METHOD: [(&str, &str); 17] = [
    ("array", "assertContainsOnlyArray"),
    ("bool", "assertContainsOnlyBool"),
    ("boolean", "assertContainsOnlyBool"),
    ("callable", "assertContainsOnlyCallable"),
    ("double", "assertContainsOnlyFloat"),
    ("float", "assertContainsOnlyFloat"),
    ("int", "assertContainsOnlyInt"),
    ("integer", "assertContainsOnlyInt"),
    ("iterable", "assertContainsOnlyIterable"),
    ("null", "assertContainsOnlyNull"),
    ("numeric", "assertContainsOnlyNumeric"),
    ("object", "assertContainsOnlyObject"),
    ("real", "assertContainsOnlyFloat"),
    ("resource", "assertContainsOnlyResource"),
    ("resource (closed)", "assertContainsOnlyClosedResource"),
    ("scalar", "assertContainsOnlyScalar"),
    ("string", "assertContainsOnlyString"),
];

/// Turns `assertContainsOnly('string', $items)` into
/// `assertContainsOnlyString($items)`.
#[derive(Default)]
pub struct AssertContainsOnlyMethodCall {
    class_registry: Option<Arc<Registry>>,
}

impl AssertContainsOnlyMethodCall {
    /// Judges test cases by the project-wide class hierarchy.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for AssertContainsOnlyMethodCall {
    fn name(&self) -> &'static str {
        "assert-contains-only-method-call"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        classscope::walk_mut(root, &|class| test_classes.is_test_case(class), &mut |node, scope| {
            let in_test_case = scope.kind == Kind::Class && scope.class == Some(true);
            if matches!(node, Node::ExprMethodCall(_) | Node::ExprStaticCall(_))
                && is_test_case_call(node, in_test_case)
            {
                changed |= refactor(context.arena, node);
            }
            true
        });
        changed
    }
}

/// Whether the call changed.
fn refactor<'a>(arena: &'a Arena, call: &mut Node<'a>) -> bool {
    let Some(new_name) = new_name(call) else {
        return false;
    };
    let Some(parts) = call_of(call) else {
        return false;
    };
    let Some(arguments) = parts.args.as_deref_mut() else {
        return false;
    };
    let mut exprs = Vec::new();
    if let Some(haystack) = argument_mut(arguments, "haystack", 1).and_then(|argument| argument.expr.take()) {
        exprs.push(haystack);
    }
    if let Some(message) = argument_mut(arguments, "message", 3).and_then(|argument| argument.expr.take()) {
        exprs.push(message);
    }
    let (arguments, separators) = wrap_arguments(arena, exprs, parts.close_parenthesis_tkn);
    *parts.args = Some(arguments);
    *parts.separator_tkns = Some(separators);
    rename_call(arena, call, new_name);
    true
}

/// The type-specific method an assertContainsOnly() call can become.
fn new_name(call: &mut Node<'_>) -> Option<&'static str> {
    if !call_name(call)?.eq_ignore_ascii_case("assertContainsOnly") {
        return None;
    }
    let parts = call_of(call)?;
    let arguments = parts.args.as_deref().unwrap_or_default();
    if callarg::is_first_class_callable(arguments) {
        return None;
    }
    let type_value = callarg::string_value(argument(arguments, "type", 0)?.expr.as_ref()?)?;
    argument(arguments, "haystack", 1)?.expr.as_ref()?;
    let (_, new_name) = TYPE_TO_METHOD.iter().find(|(name, _)| name.as_bytes() == type_value)?;
    // $isNativeType = false turns the type into a class name, which has no
    // type-specific method
    if let Some(native) = argument(arguments, "isNativeType", 2) {
        let constant = native.expr.as_ref().and_then(constant_name);
        if !matches!(constant.as_deref(), Some("true" | "null")) {
            return None;
        }
    }
    Some(new_name)
}

#[cfg(test)]
mod tests {
    use super::AssertContainsOnlyMethodCall;
    use rustor_base::testing::assert_rule;

    fn test_case(body: &str) -> String {
        format!(
            r"<?php

use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{{
    public function testMethod(): void
    {{
        {body}
    }}
}}
"
        )
    }

    #[test]
    fn rewrites() {
        let cases = [
            (
                r"$this->assertContainsOnly('string', ['a', 'b']);",
                r"$this->assertContainsOnlyString(['a', 'b']);",
            ),
            (
                r"$this->assertContainsOnly('double', [1.0]); $this->assertContainsOnly('resource (closed)', [$closed]);",
                r"$this->assertContainsOnlyFloat([1.0]); $this->assertContainsOnlyClosedResource([$closed]);",
            ),
            (
                r"self::assertContainsOnly('string', ['a'], null, 'some message');",
                r"self::assertContainsOnlyString(['a'], 'some message');",
            ),
            (
                r"self::assertContainsOnly('int', [1], true);",
                r"self::assertContainsOnlyInt([1]);",
            ),
            (
                "$this->assertContainsOnly(\n            'int',\n            [1],\n        );",
                r"$this->assertContainsOnlyInt([1]);",
            ),
        ];
        for (source, expected) in cases {
            assert_rule(
                &AssertContainsOnlyMethodCall::default(),
                &test_case(source),
                &test_case(expected),
            );
        }
    }

    #[test]
    fn skips() {
        let bodies = [
            r"$this->assertContainsOnly(\stdClass::class, [new \stdClass()]);",
            r"$this->assertContainsOnly('string', ['a'], false); $this->assertContainsOnly('string', ['a'], $isNativeType);",
            r"$this->assertContainsOnly($type, ['a']);",
        ];
        for body in bodies {
            let source = test_case(body);
            assert_rule(&AssertContainsOnlyMethodCall::default(), &source, &source);
        }
        let source = r"<?php final class Service { public function run(): void { $this->assertContainsOnly('string', ['a']); } }";
        assert_rule(&AssertContainsOnlyMethodCall::default(), source, source);
    }
}
