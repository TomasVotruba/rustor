//! Writes lowercase response header names in their canonical form, which saves a conversion on SAPIs such as
//! FrankenPHP.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::is_first_class_callable;
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::headername::{canonical, rewrite_literal};
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::symfony::{RESPONSE_CLASS, is_class_name, is_instance_of};

const RESPONSE_HEADER_BAG_CLASS: &str = "Symfony\\Component\\HttpFoundation\\ResponseHeaderBag";

/// EventStreamResponse is left out, as it merges its default headers by case-sensitive name.
const RESPONSE_CLASSES: &[&str] = &[
    RESPONSE_CLASS,
    "Symfony\\Component\\HttpFoundation\\BinaryFileResponse",
    "Symfony\\Component\\HttpFoundation\\JsonResponse",
    "Symfony\\Component\\HttpFoundation\\RedirectResponse",
    "Symfony\\Component\\HttpFoundation\\StreamedResponse",
];

/// Turns `$response->headers->set('x-request-id', $id)` into `$response->headers->set('X-Request-Id', $id)`, and
/// the same in `$response->headers->add([...])` and in the headers passed to a Response constructor.
#[derive(Default)]
pub struct CanonicalResponseHeaderName {
    class_registry: Option<Arc<Registry>>,
}

impl CanonicalResponseHeaderName {
    /// Sees subclasses of Response among the scanned files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        CanonicalResponseHeaderName {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for CanonicalResponseHeaderName {
    fn name(&self) -> &'static str {
        "canonical-response-header-name"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut names: HashSet<usize> = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let found = match node {
                    Node::ExprNew(new)
                        if new.class.as_ref().is_some_and(|class| {
                            RESPONSE_CLASSES.iter().any(|response| is_class_name(class, response))
                        }) =>
                    {
                        array_keys(argument(new.args.as_deref().unwrap_or_default(), "headers", 2))
                    }
                    Node::ExprMethodCall(call) => {
                        let arguments = call.args.as_deref().unwrap_or_default();
                        let found = match identifier_name(call.method.as_ref()) {
                            Some(method) if method.eq_ignore_ascii_case("add") => {
                                array_keys(argument(arguments, "headers", 0))
                            }
                            Some(method) if method.eq_ignore_ascii_case("set") => match argument(arguments, "key", 0) {
                                Some(key @ Node::ScalarString(_)) => vec![key],
                                _ => Vec::new(),
                            },
                            _ => Vec::new(),
                        };
                        if found.is_empty()
                            || !call
                                .var
                                .as_ref()
                                .is_some_and(|var| is_response_header_bag(&resolver, var, scope))
                        {
                            Vec::new()
                        } else {
                            found
                        }
                    }
                    _ => Vec::new(),
                };
                names.extend(found.into_iter().filter(|name| is_lowercase(name)).map(node_address));
            });
        }
        if names.is_empty() {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if names.contains(&node_address(node))
                && let Node::ScalarString(string) = node
            {
                changed |= rewrite_literal(context.arena, string, canonical);
            }
            true
        });
        changed
    }
}

/// The argument by name, or else at the position, as Rector's `getArg()` finds it; None for a first-class callable.
fn argument<'t, 'a>(arguments: &'t [Node<'a>], name: &str, position: usize) -> Option<&'t Node<'a>> {
    if is_first_class_callable(arguments) {
        return None;
    }
    let named = arguments.iter().find_map(|node| match node {
        Node::Argument(argument)
            if identifier_name(argument.name.as_ref()).is_some_and(|argument_name| argument_name == name) =>
        {
            argument.expr.as_ref()
        }
        _ => None,
    });
    named.or_else(|| match arguments.get(position)? {
        Node::Argument(argument) if argument.name.is_none() && argument.variadic_tkn.is_none() => {
            argument.expr.as_ref()
        }
        _ => None,
    })
}

/// The string keys of an array literal.
fn array_keys<'t, 'a>(array: Option<&'t Node<'a>>) -> Vec<&'t Node<'a>> {
    let Some(Node::ExprArray(array)) = array else {
        return Vec::new();
    };
    array
        .items
        .iter()
        .flatten()
        .filter_map(|item| match item {
            Node::ExprArrayItem(item) => match item.key.as_ref() {
                Some(key @ Node::ScalarString(_)) => Some(key),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// Whether the literal holds a lowercase header name, see [`canonical`].
fn is_lowercase(name: &Node<'_>) -> bool {
    let Node::ScalarString(string) = name else {
        return false;
    };
    let raw = text(string.string_tkn.and_then(|token| token.value));
    raw.len() >= 2 && !raw.contains('\\') && canonical(&raw[1..raw.len() - 1]).is_some()
}

/// Whether the expression is the headers of a Response, or proven a ResponseHeaderBag.
fn is_response_header_bag<'t, 'a>(
    resolver: &Resolver<'t, 'a, '_>,
    expr: &Node<'_>,
    scope: &objecttype::Scope<'t, 'a>,
) -> bool {
    if let Node::ExprPropertyFetch(fetch) = expr
        && identifier_name(fetch.prop.as_ref()) == Some("headers")
        && fetch
            .var
            .as_ref()
            .is_some_and(|receiver| is_instance_of(resolver, receiver, scope, &[RESPONSE_CLASS]))
    {
        return true;
    }
    is_instance_of(resolver, expr, scope, &[RESPONSE_HEADER_BAG_CLASS])
}

#[cfg(test)]
mod tests {
    use super::CanonicalResponseHeaderName;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&CanonicalResponseHeaderName::default(), source, expected);
    }

    #[test]
    fn add_headers() {
        check(
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\MethodCall\CanonicalResponseHeaderNameRector\Fixture;

use Symfony\Component\HttpFoundation\Response;

final class AddHeaders
{
    public function run(Response $response, array $headers)
    {
        $response->headers->add([
            'x-request-id' => 'abc',
            'ETag' => '"abc"',
            ...$headers,
        ]);
    }
}"#,
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\MethodCall\CanonicalResponseHeaderNameRector\Fixture;

use Symfony\Component\HttpFoundation\Response;

final class AddHeaders
{
    public function run(Response $response, array $headers)
    {
        $response->headers->add([
            'X-Request-Id' => 'abc',
            'ETag' => '"abc"',
            ...$headers,
        ]);
    }
}"#,
        );
    }

    #[test]
    fn lowercase_name() {
        check(
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\MethodCall\CanonicalResponseHeaderNameRector\Fixture;

use Symfony\Component\HttpFoundation\JsonResponse;
use Symfony\Component\HttpFoundation\Response;
use Symfony\Component\HttpFoundation\ResponseHeaderBag;

final class LowercaseName
{
    public function run(Response $response, JsonResponse $jsonResponse, ResponseHeaderBag $headers)
    {
        $response->headers->set('x-request-id', 'abc');
        $response->headers->set('cache-control', 'no-store', false);
        $jsonResponse->headers->set("content-type", 'application/problem+json');
        $headers->set('vary', 'Accept');
    }
}"#,
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\MethodCall\CanonicalResponseHeaderNameRector\Fixture;

use Symfony\Component\HttpFoundation\JsonResponse;
use Symfony\Component\HttpFoundation\Response;
use Symfony\Component\HttpFoundation\ResponseHeaderBag;

final class LowercaseName
{
    public function run(Response $response, JsonResponse $jsonResponse, ResponseHeaderBag $headers)
    {
        $response->headers->set('X-Request-Id', 'abc');
        $response->headers->set('Cache-Control', 'no-store', false);
        $jsonResponse->headers->set("Content-Type", 'application/problem+json');
        $headers->set('Vary', 'Accept');
    }
}"#,
        );
    }

    #[test]
    fn named_argument() {
        check(
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\MethodCall\CanonicalResponseHeaderNameRector\Fixture;

use Symfony\Component\HttpFoundation\Response;

final class NamedArgument
{
    public function run(Response $response, array $headers)
    {
        $response->headers->set(values: 'abc', key: 'x-request-id');
    }
}"#,
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\MethodCall\CanonicalResponseHeaderNameRector\Fixture;

use Symfony\Component\HttpFoundation\Response;

final class NamedArgument
{
    public function run(Response $response, array $headers)
    {
        $response->headers->set(values: 'abc', key: 'X-Request-Id');
    }
}"#,
        );
    }

    #[test]
    fn response_constructor() {
        check(
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\MethodCall\CanonicalResponseHeaderNameRector\Fixture;

use Symfony\Component\HttpFoundation\BinaryFileResponse;
use Symfony\Component\HttpFoundation\JsonResponse;
use Symfony\Component\HttpFoundation\RedirectResponse;
use Symfony\Component\HttpFoundation\Response;
use Symfony\Component\HttpFoundation\StreamedResponse;

final class ResponseConstructor
{
    public function run(Response $response, array $headers)
    {
        new Response('', 200, ['x-request-id' => 'abc', 'ETag' => '"abc"']);
        new JsonResponse([], headers: ['x-request-id' => 'abc']);
        new RedirectResponse('/', 302, ['x-request-id' => 'abc']);
        new StreamedResponse(null, 200, ['x-request-id' => 'abc']);
        new BinaryFileResponse('file.txt', 200, ['x-request-id' => 'abc']);
    }
}"#,
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\MethodCall\CanonicalResponseHeaderNameRector\Fixture;

use Symfony\Component\HttpFoundation\BinaryFileResponse;
use Symfony\Component\HttpFoundation\JsonResponse;
use Symfony\Component\HttpFoundation\RedirectResponse;
use Symfony\Component\HttpFoundation\Response;
use Symfony\Component\HttpFoundation\StreamedResponse;

final class ResponseConstructor
{
    public function run(Response $response, array $headers)
    {
        new Response('', 200, ['X-Request-Id' => 'abc', 'ETag' => '"abc"']);
        new JsonResponse([], headers: ['X-Request-Id' => 'abc']);
        new RedirectResponse('/', 302, ['X-Request-Id' => 'abc']);
        new StreamedResponse(null, 200, ['X-Request-Id' => 'abc']);
        new BinaryFileResponse('file.txt', 200, ['X-Request-Id' => 'abc']);
    }
}"#,
        );
    }

    #[test]
    fn skip_not_response_header_bag() {
        check(
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\MethodCall\CanonicalResponseHeaderNameRector\Fixture;

use Symfony\Component\HttpFoundation\HeaderBag;
use Symfony\Component\HttpFoundation\ParameterBag;
use Symfony\Component\HttpFoundation\Request;
use Symfony\Component\HttpFoundation\Response;

final class SkipNotResponseHeaderBag
{
    public function run(Request $request, HeaderBag $headerBag, ParameterBag $parameterBag, Response $response, string $name)
    {
        $request->headers->set('x-request-id', 'abc');
        $headerBag->set('x-request-id', 'abc');
        $parameterBag->set('x-request-id', 'abc');
        $request->headers->add(['x-request-id' => 'abc']);
        $response->headers->get('x-request-id');
        $response->headers->set('ETag', '"abc"');
        $response->headers->set('X-Request-Id', 'abc');
        $response->headers->set($name, 'abc');
        $response->headers->set('x request id', 'abc');
    }
}"#,
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\MethodCall\CanonicalResponseHeaderNameRector\Fixture;

use Symfony\Component\HttpFoundation\HeaderBag;
use Symfony\Component\HttpFoundation\ParameterBag;
use Symfony\Component\HttpFoundation\Request;
use Symfony\Component\HttpFoundation\Response;

final class SkipNotResponseHeaderBag
{
    public function run(Request $request, HeaderBag $headerBag, ParameterBag $parameterBag, Response $response, string $name)
    {
        $request->headers->set('x-request-id', 'abc');
        $headerBag->set('x-request-id', 'abc');
        $parameterBag->set('x-request-id', 'abc');
        $request->headers->add(['x-request-id' => 'abc']);
        $response->headers->get('x-request-id');
        $response->headers->set('ETag', '"abc"');
        $response->headers->set('X-Request-Id', 'abc');
        $response->headers->set($name, 'abc');
        $response->headers->set('x request id', 'abc');
    }
}"#,
        );
    }

    #[test]
    fn skip_other_constructor() {
        check(
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\MethodCall\CanonicalResponseHeaderNameRector\Fixture;

use Symfony\Component\HttpFoundation\EventStreamResponse;
use Symfony\Component\HttpFoundation\Response;

final class SkipOtherConstructor
{
    public function run(Response $response, array $headers)
    {
        new EventStreamResponse(null, 200, ['connection' => 'close']);
        new Response('', 200, $headers);
        new Response('', 200, ['X-Request-Id' => 'abc', 'abc']);
        new \ArrayObject(['x-request-id' => 'abc']);
    }
}"#,
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\MethodCall\CanonicalResponseHeaderNameRector\Fixture;

use Symfony\Component\HttpFoundation\EventStreamResponse;
use Symfony\Component\HttpFoundation\Response;

final class SkipOtherConstructor
{
    public function run(Response $response, array $headers)
    {
        new EventStreamResponse(null, 200, ['connection' => 'close']);
        new Response('', 200, $headers);
        new Response('', 200, ['X-Request-Id' => 'abc', 'abc']);
        new \ArrayObject(['x-request-id' => 'abc']);
    }
}"#,
        );
    }
}
