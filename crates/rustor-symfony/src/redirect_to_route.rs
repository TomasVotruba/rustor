//! Shortens a redirect to a generated route URL in a controller - port of Rector's RedirectToRouteRector.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{ExprMethodCall, Node};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::positional_arguments;
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::localcallee::is_this;
use rustor_base::rule::internal::nodeutil::{identifier_name, move_leading_trivia};
use rustor_base::rule::internal::nodewalk::replace;
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::phpunit::new_this_call;
use rustor_base::rule::internal::symfony::{in_controller, is_identifier, is_name, new_short_array};

const URL_GENERATOR_INTERFACE: &str = "Symfony\\Component\\Routing\\Generator\\UrlGeneratorInterface";

/// Replaces `$this->redirect($this->generateUrl('route', $parameters))` in a Symfony controller with
/// `$this->redirectToRoute('route', $parameters)`.
///
/// Rector rewrites a `redirect()` call on any receiver; this only on `$this`.
#[derive(Default)]
pub struct RedirectToRoute {
    class_registry: Option<Arc<Registry>>,
}

impl RedirectToRoute {
    /// Resolves controller hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        RedirectToRoute {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for RedirectToRoute {
    fn name(&self) -> &'static str {
        "redirect-to-route"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut redirects = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                if let Node::ExprMethodCall(call) = node
                    && is_this_call(call, "redirect")
                    && in_controller(&resolver, scope)
                    && is_route_redirect(call)
                {
                    redirects.insert(node_address(node));
                }
            });
        }
        if redirects.is_empty() {
            return false;
        }
        replace(root, &mut |node| {
            if !redirects.contains(&node_address(node)) {
                return None;
            }
            let Node::ExprMethodCall(call) = node else {
                return None;
            };
            let mut redirect_exprs = take_exprs(call);
            let mut url_exprs = match redirect_exprs.first_mut() {
                Some(Node::ExprMethodCall(generate_url)) => take_exprs(generate_url),
                _ => return None,
            };
            url_exprs.truncate(2);
            let redirect_has_status = redirect_exprs.len() > 1;
            let mut arguments = url_exprs;
            if arguments.len() == 1 && redirect_has_status {
                arguments.push(new_short_array(arena, Vec::new()));
            }
            if redirect_has_status {
                arguments.extend(redirect_exprs.drain(1..));
            }
            let mut replacement = new_this_call(arena, "redirectToRoute", arguments);
            move_leading_trivia(arena, node, &mut replacement);
            Some(replacement)
        });
        true
    }
}

fn is_this_call(call: &ExprMethodCall<'_>, name: &str) -> bool {
    is_identifier(call.method.as_ref(), name) && is_this(call.var.as_ref())
}

/// Whether the redirect takes `$this->generateUrl(...)` the way redirectToRoute() can take over.
fn is_route_redirect(call: &ExprMethodCall<'_>) -> bool {
    let Some(redirect_arguments) = positional_arguments(call.args.as_deref().unwrap_or_default()) else {
        return false;
    };
    if redirect_arguments.is_empty() || redirect_arguments.len() > 2 {
        return false;
    }
    let Some(Node::ExprMethodCall(generate_url)) = redirect_arguments[0].expr.as_ref() else {
        return false;
    };
    if !is_this_call(generate_url, "generateUrl") {
        return false;
    }
    let Some(url_arguments) = positional_arguments(generate_url.args.as_deref().unwrap_or_default()) else {
        return false;
    };
    if url_arguments.is_empty() || url_arguments.len() > 3 {
        return false;
    }
    url_arguments.len() < 3 || url_arguments[2].expr.as_ref().is_some_and(is_absolute_path)
}

/// Reports `UrlGeneratorInterface::ABSOLUTE_PATH`, the default reference type redirectToRoute() generates.
fn is_absolute_path(expr: &Node<'_>) -> bool {
    let Node::ExprClassConstFetch(fetch) = expr else {
        return false;
    };
    identifier_name(fetch.r#const.as_ref()) == Some("ABSOLUTE_PATH")
        && is_name(
            fetch.class.as_ref().and_then(resolved_name).unwrap_or_default(),
            URL_GENERATOR_INTERFACE,
        )
}

/// Takes the argument expressions out of a call.
fn take_exprs<'a>(call: &mut ExprMethodCall<'a>) -> Vec<Node<'a>> {
    call.args
        .iter_mut()
        .flatten()
        .filter_map(|argument| match argument {
            Node::Argument(argument) => argument.expr.take(),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::RedirectToRoute;
    use rustor_base::testing::assert_rule;

    #[test]
    fn shortens_a_redirect_to_a_generated_url() {
        assert_rule(
            &RedirectToRoute::default(),
            "<?php
use Symfony\\Bundle\\FrameworkBundle\\Controller\\AbstractController;
class AppController extends AbstractController
{
    public function someAction()
    {
        return $this->redirect($this->generateUrl('homepage', ['id' => 1]));
    }
}",
            "<?php
use Symfony\\Bundle\\FrameworkBundle\\Controller\\AbstractController;
class AppController extends AbstractController
{
    public function someAction()
    {
        return $this->redirectToRoute('homepage', ['id' => 1]);
    }
}",
        );
    }

    #[test]
    fn keeps_the_status_with_empty_parameters() {
        assert_rule(
            &RedirectToRoute::default(),
            "<?php
use Symfony\\Bundle\\FrameworkBundle\\Controller\\Controller;
class AppController extends Controller
{
    public function someAction()
    {
        return $this->redirect($this->generateUrl('homepage'), 301);
    }
}",
            "<?php
use Symfony\\Bundle\\FrameworkBundle\\Controller\\Controller;
class AppController extends Controller
{
    public function someAction()
    {
        return $this->redirectToRoute('homepage', [], 301);
    }
}",
        );
    }

    #[test]
    fn skips_a_relative_path_url() {
        let source = "<?php
use Symfony\\Bundle\\FrameworkBundle\\Controller\\AbstractController;
use Symfony\\Component\\Routing\\Generator\\UrlGeneratorInterface;
class AppController extends AbstractController
{
    public function someAction()
    {
        return $this->redirect($this->generateUrl('homepage', [], UrlGeneratorInterface::RELATIVE_PATH));
    }
}";
        assert_rule(&RedirectToRoute::default(), source, source);
    }

    #[test]
    fn skips_a_class_that_is_not_a_controller() {
        let source = "<?php
class AppService
{
    public function someAction()
    {
        return $this->redirect($this->generateUrl('homepage'));
    }
}";
        assert_rule(&RedirectToRoute::default(), source, source);
    }
}
