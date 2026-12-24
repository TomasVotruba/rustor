//! Turns assert() calls in a test case or a Behat context into PHPUnit asserts:
//! `assert($a === 5)` becomes `$this->assertSame(5, $a)`, as do `==`,
//! `!== null`, a bool cast, method_exists() and an instanceof of a named class.
//! Where no test case `$this` is at hand - a static method or closure, a nested
//! function or anonymous class, a Behat context - it calls
//! `\PHPUnit\Framework\Assert::`.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Arena, ExprFunctionCall, Node};
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall::{is_constant, single_name_part};
use rustor_base::rule::internal::nodeutil::{has_modifier, text};
use rustor_base::rule::internal::nodewalk::{
    clone, comment_text, inspect, leading_token, replace, set_leading_trivia, token_comments,
};
use rustor_base::rule::internal::phpunit::{TestClasses, class_constant, new_static_assert_call, new_this_call};

const BEHAT_CONTEXT: &str = "Behat\\Behat\\Context\\Context";

/// Replaces assert() in tests with the matching PHPUnit assert.
#[derive(Default)]
pub struct AssertFuncCallToPhpunitAssert {
    class_registry: Option<Arc<Registry>>,
}

impl AssertFuncCallToPhpunitAssert {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for AssertFuncCallToPhpunitAssert {
    fn name(&self) -> &'static str {
        "assert-func-call-to-phpunit-assert"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["assert"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let static_calls = assert_calls(root, context, &test_classes);
        if static_calls.is_empty() {
            return false;
        }
        let mut changed = false;
        replace(root, &mut |node| {
            let Node::ExprFunctionCall(call) = &*node else {
                return None;
            };
            let use_static = *static_calls.get(&call_key(call))?;
            let replacement = to_assert_call(context.arena, node, use_static);
            changed |= replacement.is_some();
            replacement
        });
        changed
    }
}

/// Each assert() call of a test case or Behat context, mapped to whether it
/// must call Assert:: statically.
fn assert_calls(root: &Node<'_>, context: &FileContext<'_>, test_classes: &TestClasses) -> HashMap<usize, bool> {
    let resolver = context.file_object_types(root);
    let mut static_calls = HashMap::new();
    inspect(root, &mut |node| {
        let Node::StmtClass(class) = node else {
            return true;
        };
        let is_behat = attributes_resolved_name(&class.attributes)
            .is_some_and(|name| resolver.is_subtype(name.strip_prefix('\\').unwrap_or(name), BEHAT_CONTEXT));
        if !is_behat && !test_classes.is_test_case(class) {
            return true;
        }
        for statement in class.stmts.iter().flatten() {
            if let Node::StmtClassMethod(method) = statement
                && let Some(body) = &method.stmt
            {
                collect(body, is_behat || has_modifier(method, "static"), &mut static_calls);
            }
        }
        false
    });
    static_calls
}

fn call_key(call: &ExprFunctionCall<'_>) -> usize {
    std::ptr::from_ref(call) as usize
}

/// Records the assert() calls under node, each with whether `$this` is out of
/// reach there.
fn collect(node: &Node<'_>, use_static: bool, static_calls: &mut HashMap<usize, bool>) {
    inspect(node, &mut |child| {
        if std::ptr::eq(child, node) {
            return true;
        }
        match child {
            Node::ExprClosure(closure) if closure.static_tkn.is_some() => {
                collect(child, true, static_calls);
                false
            }
            Node::ExprArrowFunction(function) if function.static_tkn.is_some() => {
                collect(child, true, static_calls);
                false
            }
            Node::StmtClass(_) | Node::StmtFunction(_) => {
                collect(child, true, static_calls);
                false
            }
            Node::ExprFunctionCall(call) => {
                if single_name_part(call.function.as_ref())
                    .is_some_and(|part| text(part.value).eq_ignore_ascii_case("assert"))
                {
                    static_calls.insert(call_key(call), use_static);
                }
                true
            }
            _ => true,
        }
    });
}

fn to_assert_call<'a>(arena: &'a Arena, node: &Node<'a>, use_static: bool) -> Option<Node<'a>> {
    let Node::ExprFunctionCall(call) = node else {
        return None;
    };
    let mut arguments = std::vec::Vec::new();
    for argument in call.args.iter().flatten() {
        let Node::Argument(argument) = argument else {
            return None;
        };
        if argument.name.is_some() || argument.variadic_tkn.is_some() || argument.placeholder_tkn.is_some() {
            return None;
        }
        arguments.push(argument.expr.as_ref()?);
    }
    if arguments.is_empty() || arguments.len() > 2 {
        return None;
    }
    // a comment inside the call would go with it
    if comment_text(node) != token_comments(leading_token(node)) {
        return None;
    }
    let (method_name, mut exprs) = assert_of(arena, arguments[0])?;
    if let Some(message) = arguments.get(1) {
        exprs.push(clone(arena, message));
    }

    let trivia = leading_token(node).and_then(|leading| leading.free_floating);
    let mut replacement = if use_static {
        new_static_assert_call(arena, method_name, exprs)
    } else {
        new_this_call(arena, method_name, exprs)
    };
    set_leading_trivia(arena, &mut replacement, trivia);
    Some(replacement)
}

/// Maps the asserted condition to a PHPUnit assert and its arguments.
fn assert_of<'a>(arena: &'a Arena, condition: &Node<'a>) -> Option<(&'static str, std::vec::Vec<Node<'a>>)> {
    let copy = |node: &Option<Node<'a>>| node.as_ref().map(|node| clone(arena, node));
    match condition {
        Node::ExprBinaryEqual(typed) => {
            let exprs = vec![copy(&typed.right)?, copy(&typed.left)?];
            token_comments(typed.op_tkn)
                .is_empty()
                .then_some(("assertEquals", exprs))
        }
        Node::ExprBinaryIdentical(typed) => {
            let exprs = vec![copy(&typed.right)?, copy(&typed.left)?];
            token_comments(typed.op_tkn).is_empty().then_some(("assertSame", exprs))
        }
        Node::ExprBinaryNotIdentical(typed) => {
            if !typed.right.as_ref().is_some_and(|right| is_constant(right, "null")) {
                return None;
            }
            Some(("assertNotNull", vec![copy(&typed.left)?]))
        }
        Node::ExprCastBool(_) => Some(("assertTrue", vec![clone(arena, condition)])),
        Node::ExprFunctionCall(typed) => {
            let part = single_name_part(typed.function.as_ref())?;
            if !text(part.value).eq_ignore_ascii_case("method_exists") {
                return None;
            }
            Some(("assertTrue", vec![clone(arena, condition)]))
        }
        Node::ExprInstanceOf(typed) => {
            let class_name = named_class(typed.class.as_ref()?)?;
            Some((
                "assertInstanceOf",
                vec![class_constant(arena, class_name), copy(&typed.expr)?],
            ))
        }
        _ => None,
    }
}

/// Resolves the class of an instanceof written as a name, not self, static or
/// parent, nor an expression.
fn named_class<'a>(class: &Node<'a>) -> Option<&'a str> {
    if !matches!(
        class,
        Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_)
    ) {
        return None;
    }
    let resolved = resolved_name(class)?;
    let bare = resolved.strip_prefix('\\').unwrap_or(resolved).to_lowercase();
    (!matches!(bare.as_str(), "self" | "static" | "parent")).then_some(resolved)
}

#[cfg(test)]
mod tests {
    use super::AssertFuncCallToPhpunitAssert;
    use rustor_base::testing::assert_rule;

    fn rule() -> AssertFuncCallToPhpunitAssert {
        AssertFuncCallToPhpunitAssert::default()
    }

    #[test]
    fn turns_asserts_in_a_test_into_this_calls() {
        assert_rule(
            &rule(),
            "<?php\nnamespace App;\nuse PHPUnit\\Framework\\TestCase;\nfinal class SomeTest extends TestCase\n{\n    public function test($response)\n    {\n        assert((bool) $response);\n        assert($response === 'yes', 'message');\n        assert($response !== null);\n        assert($response instanceof Foo);\n    }\n}",
            "<?php\nnamespace App;\nuse PHPUnit\\Framework\\TestCase;\nfinal class SomeTest extends TestCase\n{\n    public function test($response)\n    {\n        $this->assertTrue((bool) $response);\n        $this->assertSame('yes', $response, 'message');\n        $this->assertNotNull($response);\n        $this->assertInstanceOf(\\App\\Foo::class, $response);\n    }\n}",
        );
    }

    #[test]
    fn calls_assert_statically_without_a_test_case_this() {
        assert_rule(
            &rule(),
            "<?php\nuse PHPUnit\\Framework\\TestCase;\nfinal class SomeTest extends TestCase\n{\n    private static function create(string $fqcn)\n    {\n        $exception = new $fqcn();\n        assert($exception instanceof \\Exception);\n    }\n\n    public function test($response)\n    {\n        static function () use ($response) {\n            assert((bool) $response);\n        };\n        return new class($response) {\n            public function __construct($response)\n            {\n                assert($response == 2.5);\n            }\n        };\n    }\n}",
            "<?php\nuse PHPUnit\\Framework\\TestCase;\nfinal class SomeTest extends TestCase\n{\n    private static function create(string $fqcn)\n    {\n        $exception = new $fqcn();\n        \\PHPUnit\\Framework\\Assert::assertInstanceOf(\\Exception::class, $exception);\n    }\n\n    public function test($response)\n    {\n        static function () use ($response) {\n            \\PHPUnit\\Framework\\Assert::assertTrue((bool) $response);\n        };\n        return new class($response) {\n            public function __construct($response)\n            {\n                \\PHPUnit\\Framework\\Assert::assertEquals(2.5, $response);\n            }\n        };\n    }\n}",
        );
    }

    #[test]
    fn calls_assert_statically_in_a_behat_context() {
        assert_rule(
            &rule(),
            "<?php\nuse Behat\\Behat\\Context\\Context;\nfinal class SomeContext implements Context\n{\n    public function some($response)\n    {\n        assert(method_exists($response, 'run'));\n    }\n}",
            "<?php\nuse Behat\\Behat\\Context\\Context;\nfinal class SomeContext implements Context\n{\n    public function some($response)\n    {\n        \\PHPUnit\\Framework\\Assert::assertTrue(method_exists($response, 'run'));\n    }\n}",
        );
    }

    #[test]
    fn keeps_an_assert_it_cannot_map() {
        assert_rule(
            &rule(),
            "<?php\nfinal class SomeTest extends TestCase\n{\n    public function test($response)\n    {\n        assert($response > 5);\n        assert($response instanceof static);\n        assert($response !== 5);\n    }\n}",
            "<?php\nfinal class SomeTest extends TestCase\n{\n    public function test($response)\n    {\n        assert($response > 5);\n        assert($response instanceof static);\n        assert($response !== 5);\n    }\n}",
        );
    }

    #[test]
    fn keeps_an_assert_outside_a_test() {
        assert_rule(
            &rule(),
            "<?php\nfinal class SomeService\n{\n    public function some($response)\n    {\n        assert((bool) $response);\n    }\n}",
            "<?php\nfinal class SomeService\n{\n    public function some($response)\n    {\n        assert((bool) $response);\n    }\n}",
        );
    }
}
