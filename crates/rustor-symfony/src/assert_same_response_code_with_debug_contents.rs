//! Passes the response body as the failure message of `assertSame(200, $response->getStatusCode())` in a test -
//! port of Rector's AssertSameResponseCodeWithDebugContentsRector. A local typed by an inline `@var` on its
//! assignment counts, as PHPStan trusts it.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{ExprMethodCall, Node};

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::positional_arguments;
use rustor_base::rule::internal::docblock::{doc_comment, parse_tag_line};
use rustor_base::rule::internal::docclass::{self, Imports};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, leading_token, token_text};
use rustor_base::rule::internal::phpunit::TestClasses;
use rustor_base::rule::internal::scope::{Scope, walk};
use rustor_base::rule::internal::snippet::parse_expression;
use rustor_base::rule::internal::symfony::{RESPONSE_CLASS, append_argument, is_instance_of_through_calls, is_subtype};
use rustor_base::rule::internal::types::Types;

/// Adds `(string) $response->getContent()` as the message.
#[derive(Default)]
pub struct AssertSameResponseCodeWithDebugContents {
    class_registry: Option<Arc<Registry>>,
    collector: Option<Arc<Collector>>,
}

impl AssertSameResponseCodeWithDebugContents {
    pub fn new() -> Self {
        Self::default()
    }

    /// Proves test cases, responses and method return types among every scanned file.
    pub fn with_registry(class_registry: Arc<Registry>, collector: Arc<Collector>) -> Self {
        AssertSameResponseCodeWithDebugContents {
            class_registry: Some(class_registry),
            collector: Some(collector),
        }
    }
}

impl Rule for AssertSameResponseCodeWithDebugContents {
    fn name(&self) -> &'static str {
        "assert-same-response-code-with-debug-contents"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["getstatuscode"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut contents: HashMap<usize, String> = HashMap::new();
        {
            let local_collector;
            let collector = match self.collector.as_deref() {
                Some(collector) => collector,
                None => {
                    let mut collector = Collector::new();
                    collector.collect(root);
                    local_collector = collector;
                    &local_collector
                }
            };
            let resolver = context.object_types(root, self.class_registry.as_deref());
            let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
            let imports = docclass::collect(root);
            walk(root, &mut |node, scope| {
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                let Some(Node::StmtClass(class)) = scope.class_like else {
                    return;
                };
                if !test_classes.is_test_case(class)
                    || !identifier_name(call.method.as_ref())
                        .is_some_and(|name| name.eq_ignore_ascii_case("assertSame"))
                {
                    return;
                }
                let Some(arguments) = positional_arguments(call.args.as_deref().unwrap_or_default()) else {
                    return;
                };
                let [first, second] = arguments.as_slice() else {
                    return;
                };
                if !matches!(first.expr, Some(Node::ScalarLnumber(_))) {
                    return;
                }
                let Some(Node::ExprMethodCall(status_call)) = second.expr.as_ref() else {
                    return;
                };
                if !identifier_name(status_call.method.as_ref())
                    .is_some_and(|name| name.eq_ignore_ascii_case("getStatusCode"))
                {
                    return;
                }
                let Some(receiver) = status_call.var.as_ref() else {
                    return;
                };
                if !is_instance_of_through_calls(&resolver, Some(collector), receiver, scope, &[RESPONSE_CLASS])
                    && !is_inline_doc_response(&resolver, &imports, receiver, scope)
                {
                    return;
                }
                contents.insert(
                    &**call as *const ExprMethodCall<'_> as usize,
                    format!("(string) {}->getContent()", token_text(receiver)),
                );
            });
        }
        if contents.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            if let Node::ExprMethodCall(call) = node
                && let Some(code) = contents.get(&(&**call as *const ExprMethodCall<'_> as usize))
                && let Some(content) = parse_expression(arena, code)
            {
                append_argument(arena, &mut call.args, &mut call.separator_tkns, content);
            }
            true
        });
        true
    }
}

/// Whether expr is a local variable whose assignment statement carries an inline `@var` naming a Response.
fn is_inline_doc_response<'t, 'a>(
    resolver: &Types<'_>,
    imports: &Imports,
    expr: &Node<'_>,
    scope: &Scope<'t, 'a>,
) -> bool {
    let (Node::ExprVariable(variable), Some(function)) = (expr, scope.function) else {
        return false;
    };
    let Some(name) = identifier_name(variable.name.as_ref()) else {
        return false;
    };
    let mut found = false;
    inspect(function, &mut |node| {
        if found {
            return false;
        }
        let Node::StmtExpression(statement) = node else {
            return true;
        };
        let Some(Node::ExprAssign(assign)) = statement.expr.as_ref() else {
            return true;
        };
        if !matches!(assign.var.as_ref(), Some(assigned @ Node::ExprVariable(_)) if token_text(assigned) == name) {
            return true;
        }
        let Some((_, comment)) = doc_comment(leading_token(node)) else {
            return true;
        };
        for line in comment.split('\n') {
            let Some(tag) = parse_tag_line(line) else {
                continue;
            };
            if tag.name != "@var" || !tag.variable_name().is_empty() && tag.variable_name() != name {
                continue;
            }
            if let Some(class_name) = imports.resolve(tag.r#type.trim())
                && is_subtype(resolver, &class_name, RESPONSE_CLASS)
            {
                found = true;
            }
        }
        !found
    });
    found
}

#[cfg(test)]
mod tests {
    use super::AssertSameResponseCodeWithDebugContents;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&AssertSameResponseCodeWithDebugContents::new(), source, expected);
    }

    #[test]
    fn typed_response() {
        check(
            r#"<?php

use PHPUnit\Framework\TestCase;
use Symfony\Component\HttpFoundation\Response;

class SomeTest extends TestCase
{
    public function test(Response $response)
    {
        $this->assertSame(200, $response->getStatusCode());
    }
}

class NotTest
{
    public function test(Response $response)
    {
        $this->assertSame(200, $response->getStatusCode());
    }
}"#,
            r#"<?php

use PHPUnit\Framework\TestCase;
use Symfony\Component\HttpFoundation\Response;

class SomeTest extends TestCase
{
    public function test(Response $response)
    {
        $this->assertSame(200, $response->getStatusCode(), (string) $response->getContent());
    }
}

class NotTest
{
    public function test(Response $response)
    {
        $this->assertSame(200, $response->getStatusCode());
    }
}"#,
        );
    }

    #[test]
    fn skip_custom_message() {
        let source = r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\MethodCall\AssertSameResponseCodeWithDebugContentsRector\Fixture;

use PHPUnit\Framework\TestCase;

class SkipCustomMessage extends TestCase
{
    public function test()
    {
        /** @var \Symfony\Component\HttpFoundation\Response $response */
        $response = $this->processResult();

        $this->assertSame(200, $response->getStatusCode(), 'custom message');
    }
}"#;
        check(source, source);
    }

    #[test]
    fn skip_not_response_object() {
        let source = r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\MethodCall\AssertSameResponseCodeWithDebugContentsRector\Fixture;

use PHPUnit\Framework\TestCase;

class SkipNotResponseObjectTest extends TestCase
{
    public function test(object $obj)
    {
        $this->assertSame(200, $obj->getStatusCode());
    }
}"#;
        check(source, source);
    }
}
