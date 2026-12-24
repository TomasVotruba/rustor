//! Turns `$this->assertSame()` and the other calls to PHPUnit's static
//! assertions in a test case into `self::` calls.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Arena, ExprMethodCall, ExprStaticCall, IntoNode, Node, StmtClass};
use php_parser::token::TokenId;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classscope;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodeutil::node_id;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, leading_token, replace};
use rustor_base::rule::internal::phpunit::{TestClasses, is_static_assert_method};
use rustor_base::rule::internal::tokens;

/// Rewrites `$this->` calls to static PHPUnit assertions into `self::` calls.
#[derive(Default)]
pub struct PreferPhpunitSelfCall {
    class_registry: Option<Arc<Registry>>,
}

impl PreferPhpunitSelfCall {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for PreferPhpunitSelfCall {
    fn name(&self) -> &'static str {
        "prefer-phpunit-self-call"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = &*node else {
                return true;
            };
            if !test_classes.is_test_case(class) {
                return true;
            }
            let calls = collect_class_calls(class);
            if !calls.is_empty() {
                replace(node, &mut |child| {
                    if !calls.contains(&node_id(child)) {
                        return None;
                    }
                    match child {
                        Node::ExprMethodCall(call) => {
                            changed = true;
                            Some(self_call(arena, call))
                        }
                        _ => None,
                    }
                });
            }
            true
        });
        changed
    }
}

fn collect_class_calls(class: &StmtClass<'_>) -> HashSet<usize> {
    let declared = declared_methods(class);
    let mut calls = HashSet::new();
    for statement in class.stmts.iter().flatten() {
        if let Node::StmtClassMethod(method) = statement
            && let Some(body) = &method.stmt
        {
            collect_calls(body, &declared, &mut calls);
        }
    }
    calls
}

/// Records the `$this->assert*()` calls of a method body, leaving out nested
/// classes, where `$this` is another object.
fn collect_calls(body: &Node<'_>, declared: &HashSet<String>, calls: &mut HashSet<usize>) {
    inspect(body, &mut |node| match node {
        Node::StmtClass(_) | Node::StmtFunction(_) => false,
        Node::ExprMethodCall(call) => {
            if is_static_assert_call(call, declared) {
                calls.insert(node_id(node));
            }
            true
        }
        _ => true,
    });
}

fn is_static_assert_call(call: &ExprMethodCall<'_>, declared: &HashSet<String>) -> bool {
    if !is_this(call.var.as_ref()) || is_first_class_callable(call.args.as_deref().unwrap_or_default()) {
        return false;
    }
    identifier_name(call.method.as_ref()).is_some_and(|name| {
        name.starts_with("assert") && is_static_assert_method(name) && !declared.contains(&name.to_lowercase())
    })
}

fn is_this(node: Option<&Node<'_>>) -> bool {
    matches!(node, Some(Node::ExprVariable(variable)) if identifier_name(variable.name.as_ref()) == Some("$this"))
}

fn is_first_class_callable(arguments: &[Node<'_>]) -> bool {
    arguments.iter().any(|argument| {
        matches!(argument, Node::Argument(argument) if argument.variadic_tkn.is_some() && argument.expr.is_none())
    })
}

fn declared_methods(class: &StmtClass<'_>) -> HashSet<String> {
    class
        .stmts
        .iter()
        .flatten()
        .filter_map(|statement| match statement {
            Node::StmtClassMethod(method) => identifier_name(method.name.as_ref()).map(str::to_lowercase),
            _ => None,
        })
        .collect()
}

/// Builds `self::name(...)` from `$this->name(...)`, the class name taking
/// over the variable's leading trivia.
fn self_call<'a>(arena: &'a Arena, call: &mut ExprMethodCall<'a>) -> Node<'a> {
    let trivia = call
        .var
        .as_ref()
        .and_then(leading_token)
        .and_then(|leading| leading.free_floating);
    ExprStaticCall {
        class: Some(classscope::keyword(arena, "self", trivia)),
        double_colon_tkn: Some(tokens::token(arena, TokenId::T_PAAMAYIM_NEKUDOTAYIM, "::")),
        open_curly_bracket_tkn: call.open_curly_bracket_tkn,
        call: call.method.take(),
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
    use super::PreferPhpunitSelfCall;
    use rustor_base::testing::assert_rule;

    const HEADER: &str = "<?php final class SomeTest extends \\PHPUnit\\Framework\\TestCase\n{\n";

    fn check(body: &str, expected: &str) {
        assert_rule(
            &PreferPhpunitSelfCall::default(),
            &format!("{HEADER}{body}"),
            &format!("{HEADER}{expected}"),
        );
    }

    #[test]
    fn turns_this_assertions_into_self_calls() {
        check(
            "    public function testMe()\n    {\n        $this->assertSame(1, 1);\n        $this->assertTrue(true);\n    }\n}",
            "    public function testMe()\n    {\n        self::assertSame(1, 1);\n        self::assertTrue(true);\n    }\n}",
        );
    }

    #[test]
    fn skips_the_non_static_expectations() {
        let body = "    public function testMe()\n    {\n        $this->expectException(\\RuntimeException::class);\n        $this->createMock('x')->expects($this->once());\n    }\n}";
        check(body, body);
    }

    #[test]
    fn skips_an_assertion_the_test_declares_itself() {
        let body = "    public function testMe()\n    {\n        $this->assertNonStatic(1);\n    }\n\n    public function assertNonStatic($value)\n    {\n    }\n}";
        check(body, body);
    }

    #[test]
    fn skips_assertions_on_another_object() {
        let body = "    public function testMe()\n    {\n        $this->transport()->assertCount(1);\n    }\n}";
        check(body, body);
    }
}
