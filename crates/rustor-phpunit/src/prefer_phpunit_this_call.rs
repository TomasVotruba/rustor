//! Turns `self::assertSame()` and the other static PHPUnit assertion and
//! matcher calls in a test case into `$this->` calls.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Arena, ExprMethodCall, ExprStaticCall, ExprVariable, IntoNode, Node, StmtClass};
use php_parser::token::TokenId;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::is_first_class_callable;
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier, identifier_name, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, leading_token, replace, set_leading_trivia};
use rustor_base::rule::internal::phpunit::{TestClasses, is_static_assert_method};
use rustor_base::rule::internal::tokens;

/// The TestCase instance methods Rector also moves to `$this->`.
const TEST_CASE_METHODS: [&str; 13] = [
    "createMock",
    "atLeast",
    "atLeastOnce",
    "once",
    "never",
    "any",
    "exactly",
    "atMost",
    "throwException",
    "expectException",
    "expectExceptionMessage",
    "expectExceptionCode",
    "expectExceptionMessageMatches",
];

/// Rewrites static PHPUnit calls into `$this->` calls.
#[derive(Default)]
pub struct PreferPhpunitThisCall {
    class_registry: Option<Arc<Registry>>,
}

impl PreferPhpunitThisCall {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for PreferPhpunitThisCall {
    fn name(&self) -> &'static str {
        "prefer-phpunit-this-call"
    }

    fn needles(&self) -> &'static [&'static str] {
        &[
            "assert",
            "createmock",
            "atleast",
            "once",
            "never",
            "any",
            "exactly",
            "atmost",
            "throwexception",
            "expectexception",
        ]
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
            let calls = collect_calls(class);
            if !calls.is_empty() {
                replace(node, &mut |child| match child {
                    Node::ExprStaticCall(call) if calls.contains(&(&**call as *const _ as usize)) => {
                        changed = true;
                        Some(this_call(arena, call))
                    }
                    _ => None,
                });
            }
            true
        });
        changed
    }
}

/// The `self::`/`static::` PHPUnit calls of the non-static method bodies,
/// leaving out static closures and nested classes, where `$this` is not the
/// test.
fn collect_calls(class: &StmtClass<'_>) -> HashSet<usize> {
    let declared: HashSet<String> = class
        .stmts
        .iter()
        .flatten()
        .filter_map(|statement| match statement {
            Node::StmtClassMethod(method) => identifier_name(method.name.as_ref()).map(str::to_lowercase),
            _ => None,
        })
        .collect();
    let mut calls = HashSet::new();
    for statement in class.stmts.iter().flatten() {
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        if has_modifier(method, "static") {
            continue;
        }
        let Some(body) = &method.stmt else {
            continue;
        };
        inspect(body, &mut |node| match node {
            Node::StmtClass(_) | Node::StmtFunction(_) => false,
            Node::ExprClosure(closure) => closure.static_tkn.is_none(),
            Node::ExprArrowFunction(function) => function.static_tkn.is_none(),
            Node::ExprStaticCall(call) => {
                if is_phpunit_call(call, &declared) {
                    calls.insert(&**call as *const _ as usize);
                }
                true
            }
            _ => true,
        });
    }
    calls
}

fn is_phpunit_call(call: &ExprStaticCall<'_>, declared: &HashSet<String>) -> bool {
    if !is_self_or_static(call.class.as_ref()) || is_first_class_callable(call.args.as_deref().unwrap_or_default()) {
        return false;
    }
    let Some(name) = identifier_name(call.call.as_ref()) else {
        return false;
    };
    if declared.contains(&name.to_lowercase()) {
        return false;
    }
    if name.starts_with("assert") {
        return is_static_assert_method(name);
    }
    TEST_CASE_METHODS.contains(&name)
}

fn is_self_or_static(class: Option<&Node<'_>>) -> bool {
    match class {
        Some(Node::Identifier(identifier)) => text(identifier.value).eq_ignore_ascii_case("static"),
        Some(Node::Name(name)) => match name.parts.as_deref().unwrap_or_default() {
            [Node::NamePart(part)] => text(part.value).eq_ignore_ascii_case("self"),
            _ => false,
        },
        _ => false,
    }
}

/// Builds `$this->name(...)` from `self::name(...)`, the variable taking over
/// the class name's leading trivia.
pub(crate) fn this_call<'a>(arena: &'a Arena, call: &mut ExprStaticCall<'a>) -> Node<'a> {
    let mut this = identifier(arena, TokenId::T_VARIABLE, "$this");
    if let Some(leading) = call.class.as_ref().and_then(leading_token) {
        set_leading_trivia(arena, &mut this, leading.free_floating);
    }
    ExprMethodCall {
        var: Some(
            ExprVariable {
                name: Some(this),
                ..Default::default()
            }
            .node(arena),
        ),
        object_operator_tkn: Some(tokens::token(arena, TokenId::T_OBJECT_OPERATOR, "->")),
        open_curly_bracket_tkn: call.open_curly_bracket_tkn,
        method: call.call.take(),
        close_curly_bracket_tkn: call.close_curly_bracket_tkn,
        open_parenthesis_tkn: call.open_parenthesis_tkn,
        args: call.args.take(),
        separator_tkns: call.separator_tkns.take(),
        close_parenthesis_tkn: call.close_parenthesis_tkn,
        ..Default::default()
    }
    .node(arena)
}

#[cfg(test)]
mod tests {
    use super::PreferPhpunitThisCall;
    use rustor_base::testing::assert_rule;

    const HEADER: &str = "<?php final class SomeTest extends \\PHPUnit\\Framework\\TestCase\n{\n";

    #[test]
    fn applies() {
        let cases = [
            (
                "    public function testMe()\n    {\n        self::assertSame(1, 1);\n        $matcher = static::once();\n        self::expectException('x');\n    }\n}",
                "    public function testMe()\n    {\n        $this->assertSame(1, 1);\n        $matcher = $this->once();\n        $this->expectException('x');\n    }\n}",
            ),
            (
                "    public static function testMe()\n    {\n        self::assertSame(1, 1);\n    }\n\n    public function testOther()\n    {\n        static fn () => self::assertSame(1, 1);\n    }\n}",
                "    public static function testMe()\n    {\n        self::assertSame(1, 1);\n    }\n\n    public function testOther()\n    {\n        static fn () => self::assertSame(1, 1);\n    }\n}",
            ),
            (
                "    public function testMe()\n    {\n        $results = self::getResults();\n        self::assertCustom();\n    }\n}",
                "    public function testMe()\n    {\n        $results = self::getResults();\n        self::assertCustom();\n    }\n}",
            ),
            (
                "    public function testMe()\n    {\n        $someMock = $object->execute()::createMock('stdClass');\n        Assert::assertSame(1, 1);\n    }\n}",
                "    public function testMe()\n    {\n        $someMock = $object->execute()::createMock('stdClass');\n        Assert::assertSame(1, 1);\n    }\n}",
            ),
        ];
        for (source, expected) in cases {
            assert_rule(
                &PreferPhpunitThisCall::default(),
                &format!("{HEADER}{source}"),
                &format!("{HEADER}{expected}"),
            );
        }
    }
}
