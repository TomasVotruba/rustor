//! Turns a static `Assert::assert*()` call in a test case method into
//! `$this->assert*()`, the form the rest of the test uses.

use std::sync::Arc;

use php_parser::ast::{Arena, ExprMethodCall, ExprStaticCall, ExprVariable, IntoNode, Node};
use php_parser::token::TokenId;
use php_parser::visitor::nsresolver::resolved_name;
use php_parser::visitor::walk_mut::for_each_child_mut;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier};
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token, set_leading_trivia};
use rustor_base::rule::internal::phpunit::TestClasses;
use rustor_base::rule::internal::tokens;

const ASSERT_CLASS: &str = "PHPUnit\\Framework\\Assert";

/// Rewrites Assert::assert*() calls to $this->assert*() in test cases.
#[derive(Default)]
pub struct AssertClassToThisAssert {
    class_registry: Option<Arc<Registry>>,
}

impl AssertClassToThisAssert {
    /// Judges test cases by the project-wide class hierarchy.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for AssertClassToThisAssert {
    fn name(&self) -> &'static str {
        "assert-class-to-this-assert"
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
            for statement in class.stmts.iter_mut().flatten() {
                if let Node::StmtClassMethod(method) = statement
                    && !has_modifier(method, "static")
                    && let Some(body) = &mut method.stmt
                {
                    rewrite_body(arena, body, &mut changed);
                }
            }
            true
        });
        changed
    }
}

/// Replaces the assert calls under node, skipping static closures and nested
/// classes and functions, which have their own `$this`, or none.
fn rewrite_body<'a>(arena: &'a Arena, node: &mut Node<'a>, changed: &mut bool) {
    for_each_child_mut(node, &mut |child| {
        match child {
            Node::ExprClosure(closure) if closure.static_tkn.is_some() => return,
            Node::ExprArrowFunction(function) if function.static_tkn.is_some() => return,
            Node::StmtClass(_) | Node::StmtFunction(_) => return,
            Node::ExprStaticCall(call) if is_assert_call(call) => {
                *child = this_call(arena, call);
                *changed = true;
            }
            _ => {}
        }
        rewrite_body(arena, child, changed);
    });
}

fn is_assert_call(call: &ExprStaticCall<'_>) -> bool {
    if !matches!(call.call, Some(Node::Identifier(_))) || is_first_class_callable(call) {
        return false;
    }
    call.class.as_ref().and_then(resolved_name).is_some_and(|resolved| {
        resolved
            .strip_prefix('\\')
            .unwrap_or(resolved)
            .eq_ignore_ascii_case(ASSERT_CLASS)
    })
}

fn is_first_class_callable(call: &ExprStaticCall<'_>) -> bool {
    call.args.iter().flatten().any(|argument| {
        matches!(argument, Node::Argument(argument) if argument.variadic_tkn.is_some() && argument.expr.is_none())
    })
}

/// Builds `$this->name(...)` from `Assert::name(...)`, the variable taking over
/// the class name's leading trivia.
fn this_call<'a>(arena: &'a Arena, call: &mut ExprStaticCall<'a>) -> Node<'a> {
    let mut name = identifier(arena, TokenId::T_VARIABLE, "$this");
    let trivia = call
        .class
        .as_ref()
        .and_then(leading_token)
        .and_then(|token| token.free_floating);
    set_leading_trivia(arena, &mut name, trivia);
    ExprMethodCall {
        var: Some(
            ExprVariable {
                name: Some(name),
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
    use super::AssertClassToThisAssert;
    use rustor_base::testing::assert_rule;

    #[test]
    fn rewrites_a_static_assert_call_to_this() {
        assert_rule(
            &AssertClassToThisAssert::default(),
            r"<?php
use PHPUnit\Framework\Assert;
use PHPUnit\Framework\TestCase;

final class BasicTest extends TestCase
{
    public function testMe()
    {
        Assert::assertSame(1, 1);
        foreach ($items as $item) {
            \PHPUnit\Framework\Assert::assertEquals('expected', $item);
        }
    }
}",
            r"<?php
use PHPUnit\Framework\Assert;
use PHPUnit\Framework\TestCase;

final class BasicTest extends TestCase
{
    public function testMe()
    {
        $this->assertSame(1, 1);
        foreach ($items as $item) {
            $this->assertEquals('expected', $item);
        }
    }
}",
        );
    }

    #[test]
    fn skips_an_anonymous_class_and_a_static_closure() {
        let source = r"<?php
use PHPUnit\Framework\Assert;

final class SkipTest extends TestCase
{
    public function testMe()
    {
        static fn() => Assert::assertSame(1, 1);
        $repository = new class() {
            public function getEntities(array $args = []): array
            {
                Assert::assertSame(['key' => 'value'], $args);
                return [];
            }
        };
    }
}";
        assert_rule(&AssertClassToThisAssert::default(), source, source);
    }

    #[test]
    fn skips_a_static_method() {
        let source = r"<?php
use PHPUnit\Framework\Assert;

final class SkipStaticMethod extends TestCase
{
    public static function testMe()
    {
        Assert::assertSame(1, 1);
    }
}";
        assert_rule(&AssertClassToThisAssert::default(), source, source);
    }

    #[test]
    fn skips_a_self_call_and_a_class_that_is_not_a_test_case() {
        let source = r"<?php
use PHPUnit\Framework\Assert;

final class SkipSelfCall extends TestCase
{
    public function testMe()
    {
        self::assertSame(1, 1);
    }
}

final class SkipNonTestClass
{
    public function run()
    {
        Assert::assertSame(1, 1);
    }
}";
        assert_rule(&AssertClassToThisAssert::default(), source, source);
    }
}
