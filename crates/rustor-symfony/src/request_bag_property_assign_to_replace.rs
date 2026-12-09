//! Replaces assigning a new bag to a Request bag property, deprecated in Symfony 8.1, with replace() on the bag.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::positional_arguments;
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::snippet::parse_expression;
use rustor_base::rule::internal::symfony::{REQUEST_CLASS, is_class_name, is_instance_of, set_leading};

/// The bag class each Request property holds.
fn bag_class(property: &str) -> Option<&'static str> {
    match property {
        "attributes" => Some("Symfony\\Component\\HttpFoundation\\ParameterBag"),
        "request" | "query" | "cookies" => Some("Symfony\\Component\\HttpFoundation\\InputBag"),
        "server" => Some("Symfony\\Component\\HttpFoundation\\ServerBag"),
        "files" => Some("Symfony\\Component\\HttpFoundation\\FileBag"),
        _ => None,
    }
}

/// Turns the statement `$request->query = new InputBag($values);` into `$request->query->replace($values);`, on a
/// receiver proven to be a Request. A mock is never proven one, as its constructor does not set the bags up.
#[derive(Default)]
pub struct RequestBagPropertyAssignToReplace {
    class_registry: Option<Arc<Registry>>,
}

impl RequestBagPropertyAssignToReplace {
    /// Sees subclasses of Request among the scanned files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        RequestBagPropertyAssignToReplace {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for RequestBagPropertyAssignToReplace {
    fn name(&self) -> &'static str {
        "request-bag-property-assign-to-replace"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut statements: HashSet<usize> = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Node::StmtExpression(statement) = node else {
                    return;
                };
                let Some(Node::ExprAssign(assign)) = statement.expr.as_ref() else {
                    return;
                };
                let (Some(Node::ExprPropertyFetch(fetch)), Some(Node::ExprNew(new_bag))) =
                    (assign.var.as_ref(), assign.expr.as_ref())
                else {
                    return;
                };
                let Some(bag_class) = identifier_name(fetch.prop.as_ref()).and_then(bag_class) else {
                    return;
                };
                if !new_bag
                    .class
                    .as_ref()
                    .is_some_and(|class| is_class_name(class, bag_class))
                {
                    return;
                }
                if !positional_arguments(new_bag.args.as_deref().unwrap_or_default())
                    .is_some_and(|arguments| arguments.len() <= 1)
                {
                    return;
                }
                if !fetch
                    .var
                    .as_ref()
                    .is_some_and(|var| is_instance_of(&resolver, var, scope, &[REQUEST_CLASS]))
                {
                    return;
                }
                statements.insert(node_address(node));
            });
        }
        if statements.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            if !statements.contains(&node_address(node)) {
                return true;
            }
            let Node::StmtExpression(statement) = node else {
                return true;
            };
            let Some(Node::ExprAssign(assign)) = statement.expr.as_mut() else {
                return true;
            };
            let Some(mut replace) = parse_expression(arena, "$bag->replace([])") else {
                return true;
            };
            let Node::ExprMethodCall(call) = &mut replace else {
                return true;
            };
            let argument = match assign.expr.as_mut() {
                Some(Node::ExprNew(new_bag)) => new_bag.args.as_mut().and_then(|arguments| arguments.pop()),
                _ => None,
            };
            call.var = assign.var.take();
            if let Some(mut argument) = argument {
                if let Node::Argument(typed) = &mut argument
                    && let Some(expr) = typed.expr.as_mut()
                {
                    set_leading(arena, expr, None);
                }
                if let Some(slot) = call.args.as_mut().and_then(|arguments| arguments.first_mut()) {
                    *slot = argument;
                }
            }
            statement.expr = Some(replace);
            false
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::RequestBagPropertyAssignToReplace;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RequestBagPropertyAssignToReplace::default(), source, expected);
    }

    #[test]
    fn replaces_the_bags_of_a_request() {
        check(
            r#"<?php
use Symfony\Component\HttpFoundation\FileBag;
use Symfony\Component\HttpFoundation\InputBag;
use Symfony\Component\HttpFoundation\ParameterBag;
use Symfony\Component\HttpFoundation\Request;
use Symfony\Component\HttpFoundation\ServerBag;
function run(Request $request, array $server)
{
    $request->attributes = new ParameterBag(['_route' => 'home']);
    $request->query = new InputBag(['page' => 2]);
    $request->cookies = new InputBag();
    $request->server = new ServerBag($server);
    $request->files = new FileBag([]);
}"#,
            r#"<?php
use Symfony\Component\HttpFoundation\FileBag;
use Symfony\Component\HttpFoundation\InputBag;
use Symfony\Component\HttpFoundation\ParameterBag;
use Symfony\Component\HttpFoundation\Request;
use Symfony\Component\HttpFoundation\ServerBag;
function run(Request $request, array $server)
{
    $request->attributes->replace(['_route' => 'home']);
    $request->query->replace(['page' => 2]);
    $request->cookies->replace([]);
    $request->server->replace($server);
    $request->files->replace([]);
}"#,
        );
    }

    #[test]
    fn replaces_a_bag_of_a_request_subclass() {
        check(
            r#"<?php
use Symfony\Component\HttpFoundation\InputBag;
use Symfony\Component\HttpFoundation\Request;
final class CustomRequest extends Request
{
    public function reset(): void
    {
        $this->query = new InputBag(['page' => 1]);
    }
}"#,
            r#"<?php
use Symfony\Component\HttpFoundation\InputBag;
use Symfony\Component\HttpFoundation\Request;
final class CustomRequest extends Request
{
    public function reset(): void
    {
        $this->query->replace(['page' => 1]);
    }
}"#,
        );
    }

    #[test]
    fn leaves_other_assignments_untouched() {
        check(
            r#"<?php
use Symfony\Component\HttpFoundation\HeaderBag;
use Symfony\Component\HttpFoundation\InputBag;
use Symfony\Component\HttpFoundation\ParameterBag;
use Symfony\Component\HttpFoundation\Request;
function run(Request $request, InputBag $inputBag, \stdClass $object)
{
    $request->query = $inputBag;
    $request->query = new ParameterBag(['page' => 2]);
    $request->headers = new HeaderBag(['X-Foo' => 'bar']);
    $bag = $request->query = new InputBag(['page' => 2]);
    $object->query = new InputBag(['page' => 2]);
}"#,
            r#"<?php
use Symfony\Component\HttpFoundation\HeaderBag;
use Symfony\Component\HttpFoundation\InputBag;
use Symfony\Component\HttpFoundation\ParameterBag;
use Symfony\Component\HttpFoundation\Request;
function run(Request $request, InputBag $inputBag, \stdClass $object)
{
    $request->query = $inputBag;
    $request->query = new ParameterBag(['page' => 2]);
    $request->headers = new HeaderBag(['X-Foo' => 'bar']);
    $bag = $request->query = new InputBag(['page' => 2]);
    $object->query = new InputBag(['page' => 2]);
}"#,
        );
    }

    #[test]
    fn leaves_a_mocked_request_untouched() {
        check(
            r#"<?php
use PHPUnit\Framework\TestCase;
use Symfony\Component\HttpFoundation\ParameterBag;
use Symfony\Component\HttpFoundation\Request;
final class SkipMockedRequest extends TestCase
{
    public function test(): void
    {
        $request = $this->createMock(Request::class);
        $request->attributes = new ParameterBag();
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;
use Symfony\Component\HttpFoundation\ParameterBag;
use Symfony\Component\HttpFoundation\Request;
final class SkipMockedRequest extends TestCase
{
    public function test(): void
    {
        $request = $this->createMock(Request::class);
        $request->attributes = new ParameterBag();
    }
}"#,
        );
    }
}
