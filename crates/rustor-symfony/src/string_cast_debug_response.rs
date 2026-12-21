//! Casts a `->getContent()` failure message of assertSame() in a test to string - port of Rector's
//! StringCastDebugResponseRector. getContent() may return false, which the string message parameter rejects.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{ExprCastString, IntoNode, Node};
use php_parser::token::TokenId;
use php_parser::visitor::leading::leading_token_mut;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::positional_arguments;
use rustor_base::rule::internal::classscope;
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::phpunit::TestClasses;
use rustor_base::rule::internal::tokens;

/// Casts the messages.
#[derive(Default)]
pub struct StringCastDebugResponse {
    class_registry: Option<Arc<Registry>>,
}

impl StringCastDebugResponse {
    pub fn new() -> Self {
        Self::default()
    }

    /// Proves test cases among every scanned file.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        StringCastDebugResponse {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for StringCastDebugResponse {
    fn name(&self) -> &'static str {
        "string-cast-debug-response"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["getcontent"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut calls: HashSet<usize> = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let test_classes = TestClasses::with_class_registry(tree, self.class_registry.as_deref());
            classscope::walk(tree, &mut |node, scope| {
                let (method_name, argument_nodes) = match node {
                    Node::ExprMethodCall(typed) => (typed.method.as_ref(), typed.args.as_deref()),
                    Node::ExprStaticCall(typed) => (typed.call.as_ref(), typed.args.as_deref()),
                    _ => return true,
                };
                if !test_classes.in_test_case(scope) {
                    return true;
                }
                if !identifier_name(method_name).is_some_and(|name| name.eq_ignore_ascii_case("assertSame")) {
                    return true;
                }
                let Some(arguments) = positional_arguments(argument_nodes.unwrap_or_default()) else {
                    return true;
                };
                if arguments.len() != 3 {
                    return true;
                }
                let Some(Node::ExprMethodCall(content_call)) = arguments[2].expr.as_ref() else {
                    return true;
                };
                if !identifier_name(content_call.method.as_ref())
                    .is_some_and(|name| name.eq_ignore_ascii_case("getContent"))
                {
                    return true;
                }
                calls.insert(node_address(node));
                true
            });
        }
        if calls.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if !calls.contains(&node_address(node)) {
                return true;
            }
            let arguments = match node {
                Node::ExprMethodCall(typed) => typed.args.as_mut(),
                Node::ExprStaticCall(typed) => typed.args.as_mut(),
                _ => None,
            };
            let Some(Node::Argument(argument)) = arguments.and_then(|arguments| arguments.get_mut(2)) else {
                return true;
            };
            let Some(mut content_call) = argument.expr.take() else {
                return true;
            };
            changed = true;
            let mut cast_token = tokens::token(arena, TokenId::T_STRING_CAST, "(string)");
            if let Some(leading) = leading_token_mut(&mut content_call) {
                cast_token = tokens::with_trivia(arena, cast_token, leading.free_floating);
                *leading = tokens::with_trivia(arena, leading, tokens::whitespace(arena, " "));
            }
            argument.expr = Some(
                ExprCastString {
                    cast_tkn: Some(cast_token),
                    expr: Some(content_call),
                    ..Default::default()
                }
                .node(arena),
            );
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::StringCastDebugResponse;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&StringCastDebugResponse::new(), source, expected);
    }

    #[test]
    fn skip_first_class_callable() {
        check(
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\MethodCall\StringCastDebugResponseRector\Fixture;

use PHPUnit\Framework\TestCase;
use Symfony\Component\HttpFoundation\Response;

final class SkipFirstClassCallable extends TestCase
{
    public function test(Response $response)
    {
        $this->assertSame(...);
    }
}"#,
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\MethodCall\StringCastDebugResponseRector\Fixture;

use PHPUnit\Framework\TestCase;
use Symfony\Component\HttpFoundation\Response;

final class SkipFirstClassCallable extends TestCase
{
    public function test(Response $response)
    {
        $this->assertSame(...);
    }
}"#,
        );
    }

    #[test]
    fn some_class() {
        check(
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\MethodCall\StringCastDebugResponseRector\Fixture;

use PHPUnit\Framework\TestCase;
use Symfony\Component\HttpFoundation\Response;

final class SomeClass extends TestCase
{
    public function test(Response $response)
    {
        $this->assertSame(200, $response->getStatusCode(), $response->getContent());
    }
}"#,
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\MethodCall\StringCastDebugResponseRector\Fixture;

use PHPUnit\Framework\TestCase;
use Symfony\Component\HttpFoundation\Response;

final class SomeClass extends TestCase
{
    public function test(Response $response)
    {
        $this->assertSame(200, $response->getStatusCode(), (string) $response->getContent());
    }
}"#,
        );
    }

    #[test]
    fn static_call() {
        check(
            r#"<?php

use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    public function test($client)
    {
        self::assertSame(200, $client->getResponse()->getStatusCode(), $client->getResponse()->getContent());
    }
}"#,
            r#"<?php

use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    public function test($client)
    {
        self::assertSame(200, $client->getResponse()->getStatusCode(), (string) $client->getResponse()->getContent());
    }
}"#,
        );
    }
}
