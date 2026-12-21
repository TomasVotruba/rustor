//! Spells lowercase response header names in their canonical form - port of rector-symfony's
//! CanonicalResponseHeaderNameRector. It saves a conversion on SAPIs such as FrankenPHP.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Argument, Node};

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::headername::{canonical, change_literal, set_literal};
use rustor_base::rule::internal::localvalue::sole_definition;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::scope::{self, Scope};
use rustor_base::rule::internal::symfony::{
    RESPONSE_CLASS, is_class_name, is_identifier, is_instance_of_through_calls,
};
use rustor_base::rule::internal::types::Types;

const RESPONSE_HEADER_BAG_CLASS: &str = "Symfony\\Component\\HttpFoundation\\ResponseHeaderBag";

/// The responses taking headers as the third argument. EventStreamResponse is left out, as it merges its default
/// headers by case-sensitive name.
const RESPONSE_CLASSES: &[&str] = &[
    RESPONSE_CLASS,
    "Symfony\\Component\\HttpFoundation\\BinaryFileResponse",
    "Symfony\\Component\\HttpFoundation\\JsonResponse",
    "Symfony\\Component\\HttpFoundation\\RedirectResponse",
    "Symfony\\Component\\HttpFoundation\\StreamedResponse",
];

/// Changes the names passed to `set()` and `add()` of a ResponseHeaderBag and to the constructor of a response.
#[derive(Default)]
pub struct CanonicalResponseHeaderName {
    class_registry: Option<Arc<Registry>>,
    collector: Option<Arc<Collector>>,
}

impl CanonicalResponseHeaderName {
    /// Sees response subclasses and methods returning a response among the scanned files.
    pub fn with_project(class_registry: Arc<Registry>, collector: Arc<Collector>) -> Self {
        CanonicalResponseHeaderName {
            class_registry: Some(class_registry),
            collector: Some(collector),
        }
    }

    fn is_response_header_bag<'t, 'a>(
        &self,
        root: &'t Node<'a>,
        resolver: &Types<'_>,
        expr: &Node<'_>,
        scope: &Scope<'t, 'a>,
    ) -> bool {
        let collector = self.collector.as_deref();
        let property = match expr {
            Node::ExprPropertyFetch(fetch) => Some((fetch.var.as_ref(), fetch.prop.as_ref())),
            Node::ExprNullsafePropertyFetch(fetch) => Some((fetch.var.as_ref(), fetch.prop.as_ref())),
            _ => None,
        };
        if let Some((Some(receiver), name)) = property
            && identifier_name(name) == Some("headers")
            && is_instance_of_through_calls(resolver, collector, receiver, scope, &[RESPONSE_CLASS])
        {
            return true;
        }
        // $headers = $response->headers;
        if let Node::ExprVariable(variable) = expr
            && let Some(name) = identifier_name(variable.name.as_ref())
            && let Some((Some(value), _)) = sole_definition(root, name, scope)
            && matches!(value, Node::ExprPropertyFetch(_))
        {
            return self.is_response_header_bag(root, resolver, value, scope);
        }
        is_instance_of_through_calls(resolver, collector, expr, scope, &[RESPONSE_HEADER_BAG_CLASS])
    }
}

impl Rule for CanonicalResponseHeaderName {
    fn name(&self) -> &'static str {
        "canonical-response-header-name"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["response", "add", "set"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut names: HashSet<usize> = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let resolver = context.object_types(tree, self.class_registry.as_deref());
            scope::walk(tree, &mut |node, scope| {
                let literals = match node {
                    Node::ExprNew(new) => new_names(new.class.as_ref(), new.args.as_deref().unwrap_or_default()),
                    Node::ExprMethodCall(call) => {
                        call_names(call.method.as_ref(), call.args.as_deref().unwrap_or_default())
                    }
                    _ => return,
                };
                let lowercase: Vec<usize> = literals
                    .into_iter()
                    .filter(|literal| canonical_literal(literal).is_some())
                    .map(node_address)
                    .collect();
                if lowercase.is_empty() {
                    return;
                }
                if let Node::ExprMethodCall(call) = node
                    && !call
                        .var
                        .as_ref()
                        .is_some_and(|var| self.is_response_header_bag(tree, &resolver, var, scope))
                {
                    return;
                }
                names.extend(lowercase);
            });
        }
        if names.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            if names.contains(&node_address(node))
                && let Some(raw) = canonical_literal(node)
                && let Node::ScalarString(literal) = node
            {
                set_literal(context.arena, literal, &raw);
            }
            true
        });
        true
    }
}

fn canonical_literal(node: &Node<'_>) -> Option<String> {
    match node {
        Node::ScalarString(literal) => change_literal(literal, canonical),
        _ => None,
    }
}

fn new_names<'t, 'a>(class: Option<&Node<'_>>, arguments: &'t [Node<'a>]) -> Vec<&'t Node<'a>> {
    if !class.is_some_and(|class| RESPONSE_CLASSES.iter().any(|name| is_class_name(class, name))) {
        return Vec::new();
    }
    array_keys(argument_value(arguments, "headers", 2))
}

fn call_names<'t, 'a>(method: Option<&Node<'_>>, arguments: &'t [Node<'a>]) -> Vec<&'t Node<'a>> {
    if is_identifier(method, "add") {
        array_keys(argument_value(arguments, "headers", 0))
    } else if is_identifier(method, "set") {
        argument_value(arguments, "key", 0).into_iter().collect()
    } else {
        Vec::new()
    }
}

/// The argument passed by name or at position; a placeholder makes it a closure, not a call.
fn argument_value<'t, 'a>(arguments: &'t [Node<'a>], name: &str, position: usize) -> Option<&'t Node<'a>> {
    let arguments: Vec<&Argument<'a>> = arguments
        .iter()
        .map(|argument| match argument {
            Node::Argument(argument) if argument.expr.is_some() => Some(&**argument),
            _ => None,
        })
        .collect::<Option<_>>()?;
    arguments
        .iter()
        .enumerate()
        .find(|(index, argument)| {
            argument.variadic_tkn.is_none()
                && match &argument.name {
                    Some(_) => identifier_name(argument.name.as_ref()) == Some(name),
                    None => *index == position,
                }
        })
        .and_then(|(_, argument)| argument.expr.as_ref())
}

fn array_keys<'t, 'a>(array: Option<&'t Node<'a>>) -> Vec<&'t Node<'a>> {
    let Some(Node::ExprArray(array)) = array else {
        return Vec::new();
    };
    array
        .items
        .iter()
        .flatten()
        .filter_map(|item| match item {
            Node::ExprArrayItem(item) => item.key.as_ref(),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::CanonicalResponseHeaderName;
    use rustor_base::testing::assert_rule;

    #[test]
    fn add_headers() {
        assert_rule(
            &CanonicalResponseHeaderName::default(),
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
        assert_rule(
            &CanonicalResponseHeaderName::default(),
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
        assert_rule(
            &CanonicalResponseHeaderName::default(),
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
        assert_rule(
            &CanonicalResponseHeaderName::default(),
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
        assert_rule(
            &CanonicalResponseHeaderName::default(),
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
        assert_rule(
            &CanonicalResponseHeaderName::default(),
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

    #[test]
    fn changes_a_bag_reached_through_a_variable_or_nullsafe() {
        let source = r#"<?php
use Symfony\Component\HttpFoundation\EventStreamResponse;
use Symfony\Component\HttpFoundation\Response;

function run(?Response $response, EventStreamResponse $stream)
{
    $response?->headers->set('x-request-id', 'abc');
    $stream->headers->set('x-request-id', 'abc');
    $headers = $response->headers;
    $headers->set('x-request-id', 'abc');
}"#;
        assert_rule(
            &CanonicalResponseHeaderName::default(),
            source,
            &source.replace("x-request-id", "X-Request-Id"),
        );
    }
}
