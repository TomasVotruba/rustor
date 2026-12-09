//! Reads the Route attribute's public properties instead of its getters, deprecated in Symfony 7.4.

use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::symfony::{PropertyByGetterByClass, getters_to_properties};

/// Each getter of the Route attribute and its property; getPath(), getLocalizedPaths() and getEnv() transform the
/// value and stay.
const PROPERTY_BY_GETTER_BY_CLASS: PropertyByGetterByClass<'static> = &[(
    "Symfony\\Component\\Routing\\Attribute\\Route",
    &[
        ("getHost", "host"),
        ("getName", "name"),
        ("getRequirements", "requirements"),
        ("getOptions", "options"),
        ("getDefaults", "defaults"),
        ("getSchemes", "schemes"),
        ("getMethods", "methods"),
        ("getCondition", "condition"),
        ("getPriority", "priority"),
        ("getAliases", "aliases"),
    ],
)];

/// Turns `$route->getName()` into `$route->name` on a Route attribute.
#[derive(Default)]
pub struct RouteAttributeGetterToProperty {
    class_registry: Option<Arc<Registry>>,
}

impl RouteAttributeGetterToProperty {
    /// Resolves classes declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        RouteAttributeGetterToProperty {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for RouteAttributeGetterToProperty {
    fn name(&self) -> &'static str {
        "route-attribute-getter-to-property"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        getters_to_properties(
            context.arena,
            root,
            self.class_registry.as_deref(),
            PROPERTY_BY_GETTER_BY_CLASS,
        );
        true
    }
}

#[cfg(test)]
mod tests {
    use super::RouteAttributeGetterToProperty;
    use rustor_base::testing::assert_rule;

    #[test]
    fn reads_the_properties_of_a_route_attribute() {
        assert_rule(
            &RouteAttributeGetterToProperty::default(),
            r#"<?php
use Symfony\Component\Routing\Attribute\Route;
final class Foo
{
    public function run(Route $route): array
    {
        return [$route->getName(), $route->getMethods(), $route->getDefaults(), $route->getPriority()];
    }
}"#,
            r#"<?php
use Symfony\Component\Routing\Attribute\Route;
final class Foo
{
    public function run(Route $route): array
    {
        return [$route->name, $route->methods, $route->defaults, $route->priority];
    }
}"#,
        );
    }

    #[test]
    fn leaves_the_transforming_getters_untouched() {
        assert_rule(
            &RouteAttributeGetterToProperty::default(),
            r#"<?php
use Symfony\Component\Routing\Attribute\Route;
function run(Route $route): array
{
    return [$route->getPath(), $route->getLocalizedPaths(), $route->getEnv()];
}"#,
            r#"<?php
use Symfony\Component\Routing\Attribute\Route;
function run(Route $route): array
{
    return [$route->getPath(), $route->getLocalizedPaths(), $route->getEnv()];
}"#,
        );
    }

    #[test]
    fn leaves_an_untyped_object_and_the_routing_component_route_untouched() {
        assert_rule(
            &RouteAttributeGetterToProperty::default(),
            r#"<?php
use Symfony\Component\Routing\Route;
function run($attribute, Route $route): array
{
    return [$attribute->getName(), $route->getHost()];
}"#,
            r#"<?php
use Symfony\Component\Routing\Route;
function run($attribute, Route $route): array
{
    return [$attribute->getName(), $route->getHost()];
}"#,
        );
    }
}
