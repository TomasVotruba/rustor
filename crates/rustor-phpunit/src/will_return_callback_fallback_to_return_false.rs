//! Ends a willReturnCallback() closure that only returns booleans but can fall
//! through with `return false;`, so the stub never hands back null where a bool
//! is expected.

use std::sync::Arc;

use php_parser::ast::{ExprConstFetch, IntoNode, Name, Node, StmtReturn, Vec};
use php_parser::token::TokenId;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall::is_constant;
use rustor_base::rule::internal::nodeutil::name_part;
use rustor_base::rule::internal::nodewalk::{indentation, inspect};
use rustor_base::rule::internal::phpunit::{TestClasses, call_arguments, is_test_case_call};
use rustor_base::rule::internal::tokens;

/// Appends `return false;` to a `->willReturnCallback(function () { ... })`
/// closure inside a test case when every return in it is `true` or `false` and
/// its last statement neither returns, throws, exits nor fails the test.
#[derive(Default)]
pub struct WillReturnCallbackFallbackToReturnFalse {
    class_registry: Option<Arc<Registry>>,
}

impl WillReturnCallbackFallbackToReturnFalse {
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for WillReturnCallbackFallbackToReturnFalse {
    fn name(&self) -> &'static str {
        "will-return-callback-fallback-to-return-false"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["willreturncallback"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        test_classes.inspect_bodies(root, &mut |node| {
            if !matches!(node, Node::ExprMethodCall(_)) {
                return true;
            }
            if call_arguments(node, &["willReturnCallback"]).is_none_or(|arguments| arguments.len() != 1) {
                return true;
            }
            let Node::ExprMethodCall(call) = node else {
                return true;
            };
            let Some(Node::Argument(argument)) = call.args.as_mut().and_then(|arguments| arguments.first_mut()) else {
                return true;
            };
            if argument.name.is_some() || argument.variadic_tkn.is_some() {
                return true;
            }
            let Some(Node::ExprClosure(closure)) = &mut argument.expr else {
                return true;
            };
            let statements = closure.stmts.as_deref().unwrap_or_default();
            let Some(last_statement) = statements
                .iter()
                .rev()
                .find(|statement| !matches!(statement, Node::StmtNop(_)))
            else {
                return true;
            };
            if cannot_fall_through(last_statement) || !has_only_bool_returns(statements) {
                return true;
            }
            let indent = indentation(last_statement);
            closure
                .stmts
                .get_or_insert_with(|| Vec::new_in(arena))
                .push(return_false(context, &indent));
            changed = true;
            true
        });
        changed
    }
}

/// Whether a closure's last statement ends it: a return, a throw, an exit, or
/// a test-ending fail()/markTestSkipped().
fn cannot_fall_through(statement: &Node<'_>) -> bool {
    match statement {
        Node::StmtReturn(_) | Node::StmtThrow(_) => true,
        Node::StmtExpression(typed) => match &typed.expr {
            Some(Node::ExprThrow(_) | Node::ExprExit(_)) => true,
            Some(expr @ (Node::ExprMethodCall(_) | Node::ExprStaticCall(_))) => {
                call_arguments(expr, &["fail", "markTestSkipped", "markTestIncomplete"]).is_some()
                    && is_test_case_call(expr, true)
            }
            _ => false,
        },
        _ => false,
    }
}

/// Whether the closure returns at least once and only ever `true` or `false`,
/// nested functions aside.
fn has_only_bool_returns(statements: &[Node<'_>]) -> bool {
    let mut return_count = 0;
    let mut only_bool = true;
    for statement in statements {
        inspect(statement, &mut |node| {
            match node {
                Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => {
                    return false;
                }
                Node::StmtReturn(typed) => {
                    return_count += 1;
                    let is_bool = typed
                        .expr
                        .as_ref()
                        .is_some_and(|expr| is_constant(expr, "true") || is_constant(expr, "false"));
                    if !is_bool {
                        only_bool = false;
                    }
                }
                _ => {}
            }
            only_bool
        });
    }
    only_bool && return_count > 0
}

fn return_false<'a>(context: &FileContext<'a>, indentation: &str) -> Node<'a> {
    let arena = context.arena;
    let return_token = tokens::token(arena, TokenId::T_RETURN, "return");
    let mut parts = Vec::new_in(arena);
    parts.push(name_part(arena, "false", tokens::whitespace(arena, " ")));
    StmtReturn {
        return_tkn: Some(tokens::with_trivia(
            arena,
            return_token,
            tokens::whitespace(arena, &format!("\n{indentation}")),
        )),
        expr: Some(
            ExprConstFetch {
                r#const: Some(
                    Name {
                        parts: Some(parts),
                        ..Default::default()
                    }
                    .node(arena),
                ),
                ..Default::default()
            }
            .node(arena),
        ),
        semi_colon_tkn: Some(tokens::char_token(arena, b';')),
        ..Default::default()
    }
    .node(arena)
}

#[cfg(test)]
mod tests {
    use super::WillReturnCallbackFallbackToReturnFalse;
    use rustor_base::testing::assert_rule;

    #[test]
    fn adds_return_false_after_the_last_condition() {
        assert_rule(
            &WillReturnCallbackFallbackToReturnFalse::default(),
            "<?php\nfinal class AddReturnFalse extends TestCase\n{\n    public function test()\n    {\n        $eventMock->expects($matcher)->method('checkContext')->willReturnCallback(function (...$parameters) use ($matcher) {\n            if (1 === $matcher->numberOfInvocations()) {\n                return true;\n            }\n            if (2 === $matcher->numberOfInvocations()) {\n                $this->assertSame('emails', $parameters[0]);\n\n                return false;\n            }\n        });\n    }\n}",
            "<?php\nfinal class AddReturnFalse extends TestCase\n{\n    public function test()\n    {\n        $eventMock->expects($matcher)->method('checkContext')->willReturnCallback(function (...$parameters) use ($matcher) {\n            if (1 === $matcher->numberOfInvocations()) {\n                return true;\n            }\n            if (2 === $matcher->numberOfInvocations()) {\n                $this->assertSame('emails', $parameters[0]);\n\n                return false;\n            }\n            return false;\n        });\n    }\n}",
        );
    }

    #[test]
    fn skips_a_closure_that_already_returns_fails_or_throws() {
        assert_rule(
            &WillReturnCallbackFallbackToReturnFalse::default(),
            "<?php\nfinal class SkipEnded extends TestCase\n{\n    public function test()\n    {\n        $eventMock->method('a')->willReturnCallback(function ($id) {\n            if ('service' === $id) {\n                return true;\n            }\n\n            return false;\n        });\n        $eventMock->method('b')->willReturnCallback(function (string $id): bool {\n            if ('service' === $id) {\n                return true;\n            }\n\n            self::fail('Unknown ID requested: ' . $id);\n        });\n        $eventMock->method('c')->willReturnCallback(function (string $id): bool {\n            if ('service' === $id) {\n                return true;\n            }\n\n            throw new \\Exception('Unknown ID requested: ' . $id);\n        });\n    }\n}",
            "<?php\nfinal class SkipEnded extends TestCase\n{\n    public function test()\n    {\n        $eventMock->method('a')->willReturnCallback(function ($id) {\n            if ('service' === $id) {\n                return true;\n            }\n\n            return false;\n        });\n        $eventMock->method('b')->willReturnCallback(function (string $id): bool {\n            if ('service' === $id) {\n                return true;\n            }\n\n            self::fail('Unknown ID requested: ' . $id);\n        });\n        $eventMock->method('c')->willReturnCallback(function (string $id): bool {\n            if ('service' === $id) {\n                return true;\n            }\n\n            throw new \\Exception('Unknown ID requested: ' . $id);\n        });\n    }\n}",
        );
    }

    #[test]
    fn skips_non_bool_returns_and_no_returns_at_all() {
        assert_rule(
            &WillReturnCallbackFallbackToReturnFalse::default(),
            "<?php\nfinal class SkipNonBoolReturn extends TestCase\n{\n    public function test()\n    {\n        $eventMock->method('run')->willReturnCallback(function ($id) {\n            if (1 === $id) {\n                return 1;\n            }\n            if (2 === $id) {\n                return false;\n            }\n        });\n        $eventMock->method('run')->willReturnCallback(function (...$parameters) {\n            $this->assertSame(['emails'], $parameters[0]);\n        });\n    }\n}",
            "<?php\nfinal class SkipNonBoolReturn extends TestCase\n{\n    public function test()\n    {\n        $eventMock->method('run')->willReturnCallback(function ($id) {\n            if (1 === $id) {\n                return 1;\n            }\n            if (2 === $id) {\n                return false;\n            }\n        });\n        $eventMock->method('run')->willReturnCallback(function (...$parameters) {\n            $this->assertSame(['emails'], $parameters[0]);\n        });\n    }\n}",
        );
    }
}
