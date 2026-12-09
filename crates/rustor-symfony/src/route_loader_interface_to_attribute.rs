//! Replaces the FrameworkBundle RouteLoaderInterface, deprecated in Symfony 8.2, with the #[AsRouteLoader] attribute.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrineannotation::{append_groups, parse_attribute};
use rustor_base::rule::internal::nodeutil::has_attribute;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::symfony::remove_implements;

const ROUTE_LOADER_INTERFACE: &str = "Symfony\\Bundle\\FrameworkBundle\\Routing\\RouteLoaderInterface";
const AS_ROUTE_LOADER_ATTRIBUTE: &str = "Symfony\\Component\\Routing\\Attribute\\AsRouteLoader";

/// Drops `implements RouteLoaderInterface` from a class listing it and adds `#[\...\AsRouteLoader]` unless the class
/// already carries it.
pub struct RouteLoaderInterfaceToAttribute;

impl Rule for RouteLoaderInterfaceToAttribute {
    fn name(&self) -> &'static str {
        "route-loader-interface-to-attribute"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            if class.name.is_none() || !remove_implements(arena, class, ROUTE_LOADER_INTERFACE) {
                return true;
            }
            changed = true;
            if has_attribute(
                class.attr_groups.as_deref().unwrap_or_default(),
                AS_ROUTE_LOADER_ATTRIBUTE,
            ) {
                return true;
            }
            if let Some(group) = parse_attribute(arena, &format!("\\{AS_ROUTE_LOADER_ATTRIBUTE}")) {
                append_groups(arena, node, vec![group]);
            }
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::RouteLoaderInterfaceToAttribute;
    use rustor_base::testing::assert_rule;

    #[test]
    fn swaps_the_interface_for_the_attribute() {
        assert_rule(
            &RouteLoaderInterfaceToAttribute,
            r#"<?php
use Symfony\Bundle\FrameworkBundle\Routing\RouteLoaderInterface;
final class SomeRouteLoader implements RouteLoaderInterface, \Countable
{
}"#,
            r#"<?php
use Symfony\Bundle\FrameworkBundle\Routing\RouteLoaderInterface;
#[\Symfony\Component\Routing\Attribute\AsRouteLoader]
final class SomeRouteLoader implements \Countable
{
}"#,
        );
    }

    #[test]
    fn keeps_an_existing_attribute() {
        assert_rule(
            &RouteLoaderInterfaceToAttribute,
            r#"<?php
use Symfony\Bundle\FrameworkBundle\Routing\RouteLoaderInterface;
use Symfony\Component\Routing\Attribute\AsRouteLoader;
#[AsRouteLoader]
final class WithExistingAttribute implements RouteLoaderInterface
{
}"#,
            r#"<?php
use Symfony\Bundle\FrameworkBundle\Routing\RouteLoaderInterface;
use Symfony\Component\Routing\Attribute\AsRouteLoader;
#[AsRouteLoader]
final class WithExistingAttribute
{
}"#,
        );
    }

    #[test]
    fn leaves_another_interface_untouched() {
        assert_rule(
            &RouteLoaderInterfaceToAttribute,
            r#"<?php
final class SkipOtherInterface implements \Countable
{
}"#,
            r#"<?php
final class SkipOtherInterface implements \Countable
{
}"#,
        );
    }
}
