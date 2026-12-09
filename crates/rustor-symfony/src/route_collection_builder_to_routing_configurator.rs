//! Moves a micro kernel's configureRoutes(RouteCollectionBuilder), which Symfony 5.1 deprecated, to
//! configureRouting(RoutingConfigurator).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Arena, Argument, ExprMethodCall, ExprVariable, IntoNode, Node, StmtClassMethod};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::carboncall::method_call;
use rustor_base::rule::internal::classscope::Kind;
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::methodreturn::add_type;
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, identifier_name};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, leading_token, replace, set_leading_trivia};
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::symfony::{is_class_name, rename};
use rustor_base::rule::internal::tokens;
use rustor_base::rule::internal::variablescope::has_hidden_access;

const KERNEL_CLASS: &str = "Symfony\\Component\\HttpKernel\\Kernel";
const ROUTE_COLLECTION_BUILDER_CLASS: &str = "Symfony\\Component\\Routing\\RouteCollectionBuilder";
const ROUTING_CONFIGURATOR_CLASS: &str = "Symfony\\Component\\Routing\\Loader\\Configurator\\RoutingConfigurator";

/// Turns `configureRoutes(RouteCollectionBuilder $routes)` of a Kernel subclass into
/// `configureRouting(RoutingConfigurator $routes): void`, and each `$routes->add($path, $controller, $name)` into
/// `$routes->add($name, $path)->controller($controller)`. The method changes only when every use of $routes is such a
/// three-argument add() - the builder's other methods have no configurator counterpart.
#[derive(Default)]
pub struct RouteCollectionBuilderToRoutingConfigurator {
    class_registry: Option<Arc<Registry>>,
}

impl RouteCollectionBuilderToRoutingConfigurator {
    /// Proves a class extends Kernel through project classes.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        RouteCollectionBuilderToRoutingConfigurator {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for RouteCollectionBuilderToRoutingConfigurator {
    fn name(&self) -> &'static str {
        "route-collection-builder-to-routing-configurator"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut methods: HashMap<usize, HashSet<usize>> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Node::StmtClassMethod(method) = node else {
                    return;
                };
                if scope.kind != Kind::Class {
                    return;
                }
                if !identifier_name(method.name.as_ref())
                    .is_some_and(|name| name.eq_ignore_ascii_case("configureRoutes"))
                {
                    return;
                }
                let Some(Node::Parameter(parameter)) = method.params.as_deref().and_then(|params| params.first())
                else {
                    return;
                };
                if !parameter
                    .r#type
                    .as_ref()
                    .is_some_and(|type_node| is_class_name(type_node, ROUTE_COLLECTION_BUILDER_CLASS))
                {
                    return;
                }
                if !resolver.is_subtype(&scope.class_name, KERNEL_CLASS) {
                    return;
                }
                if let Some(calls) = refactorable_calls(method) {
                    methods.insert(node_address(node), calls);
                }
            });
        }
        if methods.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            let Some(mut calls) = methods.remove(&node_address(node)) else {
                return true;
            };
            if let Node::StmtClassMethod(method) = node {
                refactor(arena, method, &mut calls);
            }
            false
        });
        true
    }
}

/// The `$routes->add(...)` calls of the method, when the parameter is used no other way.
fn refactorable_calls(method: &StmtClassMethod<'_>) -> Option<HashSet<usize>> {
    let Some(Node::Parameter(parameter)) = method.params.as_deref()?.first() else {
        return None;
    };
    let Some(Node::ExprVariable(variable)) = parameter.var.as_ref() else {
        return None;
    };
    let name = identifier_name(variable.name.as_ref())?;
    let body = method.stmt.as_ref()?;
    if has_hidden_access(body) {
        return None;
    }
    let mut calls = HashSet::new();
    let mut receivers = HashSet::new();
    inspect(body, &mut |node| {
        if let Node::ExprMethodCall(call) = node
            && let Some(receiver) = call.var.as_ref()
            && is_variable(receiver, name)
            && is_positional_add(call)
        {
            calls.insert(node_address(node));
            receivers.insert(node_address(receiver));
        }
        true
    });
    let mut used_otherwise = false;
    inspect(body, &mut |node| {
        if is_variable(node, name) && !receivers.contains(&node_address(node)) {
            used_otherwise = true;
        }
        !used_otherwise
    });
    (!used_otherwise && !calls.is_empty()).then_some(calls)
}

fn is_variable(node: &Node<'_>, name: &str) -> bool {
    matches!(node, Node::ExprVariable(variable) if identifier_name(variable.name.as_ref()) == Some(name))
}

fn is_positional_add(call: &ExprMethodCall<'_>) -> bool {
    let arguments = call.args.as_deref().unwrap_or_default();
    if !identifier_name(call.method.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("add"))
        || arguments.len() != 3
    {
        return false;
    }
    arguments.iter().all(|argument| {
        matches!(argument, Node::Argument(argument)
            if argument.expr.is_some() && argument.name.is_none() && argument.variadic_tkn.is_none())
    })
}

fn refactor<'a>(arena: &'a Arena, method: &mut StmtClassMethod<'a>, calls: &mut HashSet<usize>) {
    if let Some(Node::Parameter(parameter)) = method.params.as_deref_mut().and_then(|params| params.first_mut()) {
        let trivia = parameter
            .r#type
            .as_ref()
            .and_then(leading_token)
            .and_then(|token| token.free_floating);
        parameter.r#type = Some(fully_qualified_name(arena, ROUTING_CONFIGURATOR_CLASS, trivia));
    }
    if let Some(name) = method.name.as_mut() {
        rename(arena, name, "configureRouting");
    }
    method.colon_tkn = Some(tokens::char_token(arena, b':'));
    add_type(arena, method, "void");
    let Some(body) = method.stmt.as_mut() else {
        return;
    };
    replace(body, &mut |node| {
        if !calls.remove(&node_address(node)) {
            return None;
        }
        let mut call_node = std::mem::replace(node, ExprVariable::default().node(arena));
        let Node::ExprMethodCall(call) = &mut call_node else {
            return Some(call_node);
        };
        let mut expressions = Vec::new();
        for argument in call.args.iter_mut().flatten() {
            if let Node::Argument(argument) = argument
                && let Some(expr) = argument.expr.take()
            {
                expressions.push(expr);
            }
        }
        let [mut path, mut controller, mut route_name] = <[Node<'a>; 3]>::try_from(expressions).ok()?;
        for expr in [&mut path, &mut controller, &mut route_name] {
            set_leading_trivia(arena, expr, None);
        }
        set_leading_trivia(arena, &mut path, tokens::whitespace(arena, " "));
        let mut arguments = php_parser::ast::Vec::new_in(arena);
        for expr in [route_name, path] {
            arguments.push(
                Argument {
                    expr: Some(expr),
                    ..Default::default()
                }
                .node(arena),
            );
        }
        let mut separators = php_parser::ast::Vec::new_in(arena);
        separators.push(tokens::char_token(arena, b','));
        call.args = Some(arguments);
        call.separator_tkns = Some(separators);
        Some(method_call(arena, call_node, "controller", vec![controller]))
    });
}

#[cfg(test)]
mod tests {
    use super::RouteCollectionBuilderToRoutingConfigurator;
    use rustor_base::testing::assert_rule;

    #[test]
    fn moves_to_the_routing_configurator() {
        assert_rule(
            &RouteCollectionBuilderToRoutingConfigurator::default(),
            r#"<?php
use Symfony\Component\HttpKernel\Kernel;
use Symfony\Component\Routing\RouteCollectionBuilder;
final class ConcreteMicroKernel extends Kernel
{
    protected function configureRoutes(RouteCollectionBuilder $routes)
    {
        $routes->add('/admin', 'App\Controller\AdminController::dashboard', 'admin_dashboard');
    }
}"#,
            r#"<?php
use Symfony\Component\HttpKernel\Kernel;
use Symfony\Component\Routing\RouteCollectionBuilder;
final class ConcreteMicroKernel extends Kernel
{
    protected function configureRouting(\Symfony\Component\Routing\Loader\Configurator\RoutingConfigurator $routes): void
    {
        $routes->add('admin_dashboard', '/admin')->controller('App\Controller\AdminController::dashboard');
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_non_kernel_and_other_builder_calls_untouched() {
        let source = r#"<?php
use Symfony\Component\HttpKernel\Kernel;
use Symfony\Component\Routing\RouteCollectionBuilder;
final class SkipDifferentType
{
    protected function configureRoutes(RouteCollectionBuilder $routes)
    {
        $routes->add('/admin', 'App\Controller\AdminController::dashboard', 'admin_dashboard');
    }
}
final class SkipImport extends Kernel
{
    protected function configureRoutes(RouteCollectionBuilder $routes)
    {
        $routes->import('config/routes.yaml');
        $routes->add('/admin', 'App\Controller\AdminController::dashboard', 'admin_dashboard');
    }
}"#;
        assert_rule(&RouteCollectionBuilderToRoutingConfigurator::default(), source, source);
    }
}
