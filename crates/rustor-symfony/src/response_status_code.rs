//! Replaces an HTTP status code literal with its `Response::HTTP_*` constant - port of Rector's
//! ResponseStatusCodeRector. It covers the status argument of `new Response()` (and its subclasses),
//! `$response->setStatusCode()`, a controller's `$this->redirect()`, an `assert*()` call comparing with
//! `$response->getStatusCode()`, and a comparison with `getStatusCode()`. A receiver reached through method calls
//! and `@var`/`@return` docblocks of the scanned classes counts, null removed.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Arena, Node};

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::{is_first_class_callable, positional_arguments};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::objecttype::{Resolver, Scope, walk};
use rustor_base::rule::internal::symfony::{
    RESPONSE_CLASS, is_controller, is_instance_of_through_calls, is_subtype, status_code_constant,
};

/// What to replace in a picked node.
#[derive(Clone, Copy)]
enum Change {
    /// The literal argument at the position, a numeric string counting too.
    Argument(usize),
    /// The left operand of the comparison.
    Left,
    /// The right operand of the comparison.
    Right,
}

/// Replaces the literals.
#[derive(Default)]
pub struct ResponseStatusCode {
    class_registry: Option<Arc<Registry>>,
    collector: Option<Arc<Collector>>,
}

impl ResponseStatusCode {
    pub fn new() -> Self {
        Self::default()
    }

    /// Proves response and controller classes, and method return types, among every scanned file.
    pub fn with_registry(class_registry: Arc<Registry>, collector: Arc<Collector>) -> Self {
        ResponseStatusCode {
            class_registry: Some(class_registry),
            collector: Some(collector),
        }
    }
}

impl Rule for ResponseStatusCode {
    fn name(&self) -> &'static str {
        "response-status-code"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changes: HashMap<usize, Change> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let local_collector;
            let collector = match self.collector.as_deref() {
                Some(collector) => collector,
                None => {
                    let mut collector = Collector::new();
                    collector.collect(tree);
                    local_collector = collector;
                    &local_collector
                }
            };
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            let is_response = |expr: Option<&Node<'_>>, scope: &Scope<'_, 'a>| {
                expr.is_some_and(|expr| {
                    is_instance_of_through_calls(&resolver, Some(collector), expr, scope, &[RESPONSE_CLASS])
                })
            };
            let is_status_call = |node: Option<&Node<'_>>, scope: &Scope<'_, 'a>| {
                let Some(Node::ExprMethodCall(call)) = node else {
                    return false;
                };
                identifier_name(call.method.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("getStatusCode"))
                    && is_response(call.var.as_ref(), scope)
            };
            walk(tree, &mut |node, scope| {
                let change = match node {
                    Node::ExprNew(typed) => {
                        let is_response_class = typed.class.as_ref().is_some_and(|class| {
                            resolver.class_types(class, scope).is_some_and(|names| {
                                names.len() == 1 && is_subtype(&resolver, &names[0], RESPONSE_CLASS)
                            })
                        });
                        if !is_response_class {
                            return;
                        }
                        Change::Argument(1)
                    }
                    Node::ExprMethodCall(typed) => {
                        let arguments = typed.args.as_deref().unwrap_or_default();
                        let Some(name) = identifier_name(typed.method.as_ref()) else {
                            return;
                        };
                        if is_first_class_callable(arguments) {
                            return;
                        }
                        let lower_name = name.to_lowercase();
                        if lower_name.starts_with("assert") {
                            let compares_status = positional_arguments(arguments).is_some_and(|positional| {
                                positional.len() > 1 && is_status_call(positional[1].expr.as_ref(), scope)
                            });
                            if !compares_status {
                                return;
                            }
                            Change::Argument(0)
                        } else if lower_name == "redirect" {
                            let on_controller = typed.var.as_ref().is_some_and(|var| {
                                resolver
                                    .object_types(var, scope)
                                    .is_some_and(|names| names.len() == 1 && is_controller(&resolver, &names[0]))
                            });
                            if !on_controller {
                                return;
                            }
                            Change::Argument(1)
                        } else if lower_name == "setstatuscode" {
                            if !is_response(typed.var.as_ref(), scope) {
                                return;
                            }
                            Change::Argument(0)
                        } else {
                            return;
                        }
                    }
                    _ => {
                        let Some((left, right)) = comparison_sides(node) else {
                            return;
                        };
                        if is_status_call(left, scope) {
                            Change::Right
                        } else if is_status_call(right, scope) {
                            Change::Left
                        } else {
                            return;
                        }
                    }
                };
                changes.insert(node_address(node), change);
            });
        }
        if changes.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            let Some(change) = changes.get(&node_address(node)).copied() else {
                return true;
            };
            match change {
                Change::Argument(position) => {
                    let arguments = match node {
                        Node::ExprNew(typed) => typed.args.as_deref_mut(),
                        Node::ExprMethodCall(typed) => typed.args.as_deref_mut(),
                        _ => None,
                    };
                    replace_argument(arena, arguments.unwrap_or_default(), position);
                }
                Change::Left | Change::Right => {
                    if let Some((left, right)) = comparison_sides_mut(node) {
                        let slot = if matches!(change, Change::Left) { left } else { right };
                        let constant = slot
                            .as_ref()
                            .and_then(|literal| status_code_constant(arena, literal, false));
                        if constant.is_some() {
                            *slot = constant;
                        }
                    }
                }
            }
            true
        });
        true
    }
}

/// Swaps the literal at position for its constant, when every argument is plain and positional.
fn replace_argument<'a>(arena: &'a Arena, arguments: &mut [Node<'a>], position: usize) {
    if positional_arguments(arguments).is_none_or(|positional| positional.len() <= position) {
        return;
    }
    let Some(Node::Argument(argument)) = arguments.get_mut(position) else {
        return;
    };
    let constant = argument
        .expr
        .as_ref()
        .and_then(|literal| status_code_constant(arena, literal, true));
    if constant.is_some() {
        argument.expr = constant;
    }
}

type Sides<'t, 'a> = (Option<&'t Node<'a>>, Option<&'t Node<'a>>);
type SidesMut<'t, 'a> = (&'t mut Option<Node<'a>>, &'t mut Option<Node<'a>>);

/// The operands of a comparison.
fn comparison_sides<'t, 'a>(node: &'t Node<'a>) -> Option<Sides<'t, 'a>> {
    match node {
        Node::ExprBinaryIdentical(typed) => Some((typed.left.as_ref(), typed.right.as_ref())),
        Node::ExprBinaryNotIdentical(typed) => Some((typed.left.as_ref(), typed.right.as_ref())),
        Node::ExprBinaryEqual(typed) => Some((typed.left.as_ref(), typed.right.as_ref())),
        Node::ExprBinaryNotEqual(typed) => Some((typed.left.as_ref(), typed.right.as_ref())),
        Node::ExprBinaryGreater(typed) => Some((typed.left.as_ref(), typed.right.as_ref())),
        Node::ExprBinaryGreaterOrEqual(typed) => Some((typed.left.as_ref(), typed.right.as_ref())),
        Node::ExprBinarySmaller(typed) => Some((typed.left.as_ref(), typed.right.as_ref())),
        Node::ExprBinarySmallerOrEqual(typed) => Some((typed.left.as_ref(), typed.right.as_ref())),
        _ => None,
    }
}

/// The operand slots of a comparison.
fn comparison_sides_mut<'t, 'a>(node: &'t mut Node<'a>) -> Option<SidesMut<'t, 'a>> {
    match node {
        Node::ExprBinaryIdentical(typed) => Some((&mut typed.left, &mut typed.right)),
        Node::ExprBinaryNotIdentical(typed) => Some((&mut typed.left, &mut typed.right)),
        Node::ExprBinaryEqual(typed) => Some((&mut typed.left, &mut typed.right)),
        Node::ExprBinaryNotEqual(typed) => Some((&mut typed.left, &mut typed.right)),
        Node::ExprBinaryGreater(typed) => Some((&mut typed.left, &mut typed.right)),
        Node::ExprBinaryGreaterOrEqual(typed) => Some((&mut typed.left, &mut typed.right)),
        Node::ExprBinarySmaller(typed) => Some((&mut typed.left, &mut typed.right)),
        Node::ExprBinarySmallerOrEqual(typed) => Some((&mut typed.left, &mut typed.right)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::ResponseStatusCode;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&ResponseStatusCode::new(), Version::new(8, 4), source, expected);
    }

    /// fixture
    #[test]
    fn fixture() {
        check(
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\BinaryOp\ResponseStatusCodeRector\Fixture;

class Fixture
{
    public function index()
    {
        $response = new \Symfony\Component\HttpFoundation\Response();
        $response->setStatusCode(200);

        if ($response->getStatusCode() === 200) {}
        if (200 === $response->getStatusCode()) {}

        if ($response->getStatusCode() === 200 || $response->getStatusCode() === 201)  {}
        if ($response->getStatusCode() !== 999999) {}
    }
}"#,
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\BinaryOp\ResponseStatusCodeRector\Fixture;

class Fixture
{
    public function index()
    {
        $response = new \Symfony\Component\HttpFoundation\Response();
        $response->setStatusCode(\Symfony\Component\HttpFoundation\Response::HTTP_OK);

        if ($response->getStatusCode() === \Symfony\Component\HttpFoundation\Response::HTTP_OK) {}
        if (\Symfony\Component\HttpFoundation\Response::HTTP_OK === $response->getStatusCode()) {}

        if ($response->getStatusCode() === \Symfony\Component\HttpFoundation\Response::HTTP_OK || $response->getStatusCode() === \Symfony\Component\HttpFoundation\Response::HTTP_CREATED)  {}
        if ($response->getStatusCode() !== 999999) {}
    }
}"#,
        );
    }

    /// new response
    #[test]
    fn new_response() {
        check(
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\BinaryOp\ResponseStatusCodeRector\Fixture;

use Symfony\Component\HttpFoundation\Response;

final class NewResponse
{
    public function index()
    {
        return new Response('some_content', 200);
    }
}"#,
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\BinaryOp\ResponseStatusCodeRector\Fixture;

use Symfony\Component\HttpFoundation\Response;

final class NewResponse
{
    public function index()
    {
        return new Response('some_content', \Symfony\Component\HttpFoundation\Response::HTTP_OK);
    }
}"#,
        );
    }

    /// redirect in controller
    #[test]
    fn redirect_in_controller() {
        check(
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\BinaryOp\ResponseStatusCodeRector\Fixture;

use Symfony\Bundle\FrameworkBundle\Controller\Controller;

final class RedirectInController extends Controller
{
    public function index()
    {
        $this->redirect('some_url', 404);
    }
}"#,
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\BinaryOp\ResponseStatusCodeRector\Fixture;

use Symfony\Bundle\FrameworkBundle\Controller\Controller;

final class RedirectInController extends Controller
{
    public function index()
    {
        $this->redirect('some_url', \Symfony\Component\HttpFoundation\Response::HTTP_NOT_FOUND);
    }
}"#,
        );
    }

    /// skip first class callable assert
    #[test]
    fn skip_first_class_callable_assert() {
        let source = r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\BinaryOp\ResponseStatusCodeRector\Fixture;

final class SkipFirstClassCallableAssert
{
    public function assert(mixed $value): string
    {
        return (string) $value;
    }

    public function run(): array
    {
        return array_map($this->assert(...), ['a', 'b']);
    }
}"#;
        check(source, source);
    }

    /// skip no arg new response
    #[test]
    fn skip_no_arg_new_response() {
        let source = r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\BinaryOp\ResponseStatusCodeRector\Fixture;

use Symfony\Component\HttpFoundation\Response;

final class SkipNoArgNewResponse
{
    public function index()
    {
        return new Response('some_content');
    }
}"#;
        check(source, source);
    }

    /// assert through a docblock typed property and nullable return
    #[test]
    fn assert_through_a_docblock_typed_property_and_nullable_return() {
        check(
            r#"<?php

namespace App;

use Symfony\Component\HttpFoundation\Response;

class Client
{
    /**
     * @return Response|null
     */
    public function getResponse()
    {
    }
}

class SomeTest
{
    /** @var Client */
    protected $client;

    public function index()
    {
        $this->assertEquals(200, $this->client->getResponse()->getStatusCode());
    }
}"#,
            r#"<?php

namespace App;

use Symfony\Component\HttpFoundation\Response;

class Client
{
    /**
     * @return Response|null
     */
    public function getResponse()
    {
    }
}

class SomeTest
{
    /** @var Client */
    protected $client;

    public function index()
    {
        $this->assertEquals(\Symfony\Component\HttpFoundation\Response::HTTP_OK, $this->client->getResponse()->getStatusCode());
    }
}"#,
        );
    }

    /// skip a docblock return that is no response
    #[test]
    fn skip_a_docblock_return_that_is_no_response() {
        let source = r#"<?php

namespace App;

class Client
{
    /**
     * @return Result
     */
    public function getResponse()
    {
    }
}

class SomeTest
{
    /** @var Client */
    protected $client;

    public function index()
    {
        $this->assertEquals(200, $this->client->getResponse()->getStatusCode());
    }
}"#;
        check(source, source);
    }
}
