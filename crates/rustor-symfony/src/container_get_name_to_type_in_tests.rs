//! Fetches a service by its class rather than its name in a test - port of rector-symfony's
//! ContainerGetNameToTypeInTestsRector.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::string_value;
use rustor_base::rule::internal::classscope::Kind;
use rustor_base::rule::internal::docblock::{doc_comment, parse_tag_line};
use rustor_base::rule::internal::docclass::{self, Imports};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, leading_token};
use rustor_base::rule::internal::objecttype::{self, Resolver, Scope};
use rustor_base::rule::internal::phpunit::{TestClasses, class_constant};
use rustor_base::rule::internal::symfony::{
    is_identifier, is_instance_of, is_subtype, local_assigned_values, positional_argument, positional_argument_mut,
    replace_expr,
};
use rustor_base::servicemap::ServiceMap;

const CONTAINER_INTERFACE: &str = "Symfony\\Component\\DependencyInjection\\ContainerInterface";

/// Turns `$container->get('some_name')` in a PHPUnit test into `$container->get(\SomeType::class)`, the class the
/// Symfony container XML registers under the name. Only a class that is itself a service id resolving to the same
/// service is used, so get() keeps returning the same object. The container must be proven a ContainerInterface:
/// typed, or a local variable assigned once under an inline `@var` naming it.
#[derive(Default)]
pub struct ContainerGetNameToTypeInTests {
    class_registry: Option<Arc<Registry>>,
    service_map: Option<Arc<ServiceMap>>,
}

impl ContainerGetNameToTypeInTests {
    /// Resolves test case and container hierarchies declared in other files and service ids registered in the
    /// container; no service map changes nothing.
    pub fn new(class_registry: Option<Arc<Registry>>, service_map: Option<Arc<ServiceMap>>) -> Self {
        ContainerGetNameToTypeInTests {
            class_registry,
            service_map,
        }
    }
}

impl Rule for ContainerGetNameToTypeInTests {
    fn name(&self) -> &'static str {
        "container-get-name-to-type-in-tests"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let Some(service_map) = self.service_map.as_deref() else {
            return false;
        };
        let mut classes: HashMap<usize, String> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            let test_classes = TestClasses::with_class_registry(tree, self.class_registry.as_deref());
            let imports = docclass::collect(tree);
            objecttype::walk(tree, &mut |node, scope| {
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                if !is_identifier(call.method.as_ref(), "get") {
                    return;
                }
                let Some(Node::StmtClass(class)) = scope.class_like else {
                    return;
                };
                if scope.kind != Kind::Class || !test_classes.is_test_case(class) {
                    return;
                }
                let Some(argument) = positional_argument(call.args.as_deref().unwrap_or_default(), 0) else {
                    return;
                };
                let Some(id) = argument.expr.as_ref().and_then(string_value) else {
                    return;
                };
                let Some(service_class) = same_service_class(service_map, &String::from_utf8_lossy(&id)) else {
                    return;
                };
                if call
                    .var
                    .as_ref()
                    .is_some_and(|var| is_container(&resolver, &imports, var, scope))
                {
                    classes.insert(node_address(node), service_class);
                }
            });
        }
        if classes.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            let Some(service_class) = classes.remove(&node_address(node)) else {
                return true;
            };
            if let Node::ExprMethodCall(call) = node
                && let Some(argument) = call
                    .args
                    .as_mut()
                    .and_then(|arguments| positional_argument_mut(arguments, 0))
            {
                replace_expr(arena, argument, class_constant(arena, &service_class));
            }
            true
        });
        true
    }
}

/// The class of the named service when the class is a service id too, and both ids resolve to the same service.
fn same_service_class(service_map: &ServiceMap, id: &str) -> Option<String> {
    let service_class = service_map.service_class(id)?;
    let service_class = service_class.strip_prefix('\\').unwrap_or(service_class);
    service_map.service(service_class)?;
    (aliased_id(service_map, id) == aliased_id(service_map, service_class)).then(|| service_class.to_string())
}

fn aliased_id<'s>(service_map: &'s ServiceMap, id: &'s str) -> &'s str {
    match service_map.service(id) {
        Some(service) if !service.alias.is_empty() => &service.alias,
        _ => id,
    }
}

fn is_container<'t, 'a>(
    resolver: &Resolver<'t, 'a, '_>,
    imports: &Imports,
    expr: &Node<'_>,
    scope: &Scope<'t, 'a>,
) -> bool {
    if resolver.object_types(expr, scope).is_some() {
        return is_instance_of(resolver, expr, scope, &[CONTAINER_INTERFACE]);
    }
    inline_var_class(imports, expr, scope).is_some_and(|class| is_subtype(resolver, &class, CONTAINER_INTERFACE))
}

/// The class an inline `@var Class $name` names over the single assignment of a local variable.
fn inline_var_class(imports: &Imports, expr: &Node<'_>, scope: &Scope<'_, '_>) -> Option<String> {
    let Node::ExprVariable(variable) = expr else {
        return None;
    };
    let name = identifier_name(variable.name.as_ref())?;
    if name == "$this" {
        return None;
    }
    let function = scope.function?;
    let Node::StmtClassMethod(method) = function else {
        return None;
    };
    let body = method.stmt.as_ref()?;
    let values = local_assigned_values(None, Some(function), name)?;
    let [value] = values.as_slice() else {
        return None;
    };
    let statement = assignment_statement(body, value)?;
    let (_, comment) = doc_comment(leading_token(statement))?;
    for line in comment.split('\n') {
        let Some(tag) = parse_tag_line(line) else {
            continue;
        };
        if tag.name != "@var" || tag.variable_name() != name {
            continue;
        }
        return imports.resolve(&tag.r#type);
    }
    None
}

/// The expression statement `$name = value;`.
fn assignment_statement<'t, 'a>(body: &'t Node<'a>, value: &Node<'_>) -> Option<&'t Node<'a>> {
    let value_address = node_address(value);
    let mut found = None;
    inspect(body, &mut |node| {
        let Node::StmtExpression(statement) = node else {
            return found.is_none();
        };
        if let Some(Node::ExprAssign(assign)) = statement.expr.as_ref()
            && assign
                .expr
                .as_ref()
                .is_some_and(|expr| node_address(expr) == value_address)
        {
            found = Some(node);
        }
        found.is_none()
    });
    found
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::ContainerGetNameToTypeInTests;
    use rustor_base::servicemap::ServiceMap;
    use rustor_base::testing::assert_rule;

    const CONTAINER_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<container xmlns="http://symfony.com/schema/dic/services">
    <services>
        <service id="some_name" class="App\Some\Type"></service>
        <service id="App\Some\Type" alias="some_name" public="true"></service>
        <service id="rule.payment" class="App\Rule"></service>
        <service id="App\Extractor" class="App\Extractor"></service>
        <service id="app.awin_extractor" class="App\Extractor"></service>
    </services>
</container>"#;

    fn rule() -> ContainerGetNameToTypeInTests {
        let service_map = ServiceMap::parse(CONTAINER_XML).expect("parse the container");
        ContainerGetNameToTypeInTests::new(None, Some(Arc::new(service_map)))
    }

    #[test]
    fn changes_nothing_without_a_container() {
        let source = r#"<?php
use PHPUnit\Framework\TestCase;
use Symfony\Component\DependencyInjection\ContainerInterface;

final class SomeTest extends TestCase
{
    public function test(ContainerInterface $container)
    {
        $container->get('some_name');
    }
}"#;
        assert_rule(&ContainerGetNameToTypeInTests::default(), source, source);
    }

    #[test]
    fn fetches_a_named_service_by_its_class() {
        assert_rule(
            &rule(),
            r#"<?php
use PHPUnit\Framework\TestCase;
use Symfony\Component\DependencyInjection\ContainerInterface;

final class SomeTest extends TestCase
{
    public function test(ContainerInterface $container)
    {
        $someClass = $container->get('some_name');
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;
use Symfony\Component\DependencyInjection\ContainerInterface;

final class SomeTest extends TestCase
{
    public function test(ContainerInterface $container)
    {
        $someClass = $container->get(\App\Some\Type::class);
    }
}"#,
        );
    }

    #[test]
    fn reads_the_container_from_an_inline_var_tag() {
        assert_rule(
            &rule(),
            r#"<?php
use PHPUnit\Framework\TestCase;
use Symfony\Component\DependencyInjection\ContainerInterface;

final class SomeTest extends TestCase
{
    public function test()
    {
        /** @var ContainerInterface $container */
        $container = $this->getContainer();
        $someClass = $container->get('some_name');
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;
use Symfony\Component\DependencyInjection\ContainerInterface;

final class SomeTest extends TestCase
{
    public function test()
    {
        /** @var ContainerInterface $container */
        $container = $this->getContainer();
        $someClass = $container->get(\App\Some\Type::class);
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_class_with_no_service_id_of_its_own_or_one_that_is_another_service() {
        assert_rule(
            &rule(),
            r#"<?php
use PHPUnit\Framework\TestCase;
use Symfony\Component\DependencyInjection\ContainerInterface;

final class SomeTest extends TestCase
{
    public function test(ContainerInterface $container)
    {
        $rule = $container->get('rule.payment');
        $extractor = $container->get('app.awin_extractor');
        $unknown = $container->get('unknown');
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;
use Symfony\Component\DependencyInjection\ContainerInterface;

final class SomeTest extends TestCase
{
    public function test(ContainerInterface $container)
    {
        $rule = $container->get('rule.payment');
        $extractor = $container->get('app.awin_extractor');
        $unknown = $container->get('unknown');
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_class_that_is_no_test_and_a_receiver_of_unknown_type() {
        assert_rule(
            &rule(),
            r#"<?php
use PHPUnit\Framework\TestCase;
use Symfony\Component\DependencyInjection\ContainerInterface;

final class SomeService
{
    public function run(ContainerInterface $container)
    {
        return $container->get('some_name');
    }
}

final class SomeTest extends TestCase
{
    public function test($container)
    {
        $container->get('some_name');
        $other = $this->getContainer();
        $other->get('some_name');
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;
use Symfony\Component\DependencyInjection\ContainerInterface;

final class SomeService
{
    public function run(ContainerInterface $container)
    {
        return $container->get('some_name');
    }
}

final class SomeTest extends TestCase
{
    public function test($container)
    {
        $container->get('some_name');
        $other = $this->getContainer();
        $other->get('some_name');
    }
}"#,
        );
    }
}
