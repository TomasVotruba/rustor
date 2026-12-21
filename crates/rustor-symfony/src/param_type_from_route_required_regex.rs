//! Types a controller action parameter from the regex its route requires - port of Rector's
//! ParamTypeFromRouteRequiredRegexRector. `\d+` and `\d` give `int`, any other requirement `string`.
//!
//! Only the `Annotation\Route` class counts, like Rector; `Attribute\Route` is left alone.
//!
//! Unlike Rector, a parameter with a default value is left alone, and so is a method a scanned parent or interface
//! declares, where a new parameter type would break the signature.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docclass;
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::methodparam::{add_type, is_typeable};
use rustor_base::rule::internal::methodvoid::is_public;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::scope;
use rustor_base::rule::internal::symfony::{declared_by_ancestor, in_controller, method_annotation_route};

/// Types the parameters.
#[derive(Default)]
pub struct ParamTypeFromRouteRequiredRegex {
    class_registry: Option<Arc<Registry>>,
}

impl ParamTypeFromRouteRequiredRegex {
    /// Proves controllers and parent methods among every scanned file.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        ParamTypeFromRouteRequiredRegex {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for ParamTypeFromRouteRequiredRegex {
    fn name(&self) -> &'static str {
        "param-type-from-route-required-regex"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["route"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        // the type of each typed parameter, by node address
        let mut typed: HashMap<usize, &'static str> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = context.object_types(tree, self.class_registry.as_deref());
            let imports = docclass::collect(tree);
            scope::walk(tree, &mut |node, scope| {
                let Node::StmtClassMethod(method) = node else {
                    return;
                };
                let parameters = method.params.as_deref().unwrap_or_default();
                if !is_public(method) || parameters.is_empty() || !in_controller(&resolver, scope) {
                    return;
                }
                if declared_by_ancestor(self.class_registry.as_deref(), scope, method) {
                    return;
                }
                let Some(route) = method_annotation_route(method, &imports) else {
                    return;
                };
                let requirements = route.requirements();
                for parameter_node in parameters {
                    let Node::Parameter(parameter) = parameter_node else {
                        continue;
                    };
                    if !is_typeable(parameter)
                        || parameter
                            .modifiers
                            .as_ref()
                            .is_some_and(|modifiers| !modifiers.is_empty())
                    {
                        continue;
                    }
                    let Some(Node::ExprVariable(variable)) = parameter.var.as_ref() else {
                        continue;
                    };
                    let Some(name) = identifier_name(variable.name.as_ref()) else {
                        continue;
                    };
                    if let Some(regex) = requirements.get(name.get(1..).unwrap_or_default()) {
                        typed.insert(node_address(parameter_node), type_of(regex));
                    }
                }
            });
        }
        if typed.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            if let Some(type_name) = typed.get(&node_address(node))
                && let Node::Parameter(parameter) = node
            {
                add_type(arena, parameter, type_name);
            }
            true
        });
        true
    }
}

fn type_of(regex: &str) -> &'static str {
    match regex {
        "\\d+" | "\\d" | "d+" | "d" => "int",
        _ => "string",
    }
}

#[cfg(test)]
mod tests {
    use super::ParamTypeFromRouteRequiredRegex;
    use rustor_base::testing::assert_rule;

    #[test]
    fn multiple_params() {
        assert_rule(
            &ParamTypeFromRouteRequiredRegex::default(),
            "<?php

namespace Rector\\Symfony\\Tests\\CodeQuality\\Rector\\ClassMethod\\ParamTypeFromRouteRequiredRegexRector\\Fixture;

use Symfony\\Bundle\\FrameworkBundle\\Controller\\Controller;
use Symfony\\Component\\Routing\\Annotation\\Route;

final class MultipleParams extends Controller
{
    /**
     * @Route(
     *     requirements={\"siteId\"=\"\\d+\", \"locationId\"=\"%location_id_regex%\", \"categoryId\"=\"\\d+\"},
     * )
     */
    public function __invoke($siteId, $locationId, $categoryId)
    {
    }
}",
            "<?php

namespace Rector\\Symfony\\Tests\\CodeQuality\\Rector\\ClassMethod\\ParamTypeFromRouteRequiredRegexRector\\Fixture;

use Symfony\\Bundle\\FrameworkBundle\\Controller\\Controller;
use Symfony\\Component\\Routing\\Annotation\\Route;

final class MultipleParams extends Controller
{
    /**
     * @Route(
     *     requirements={\"siteId\"=\"\\d+\", \"locationId\"=\"%location_id_regex%\", \"categoryId\"=\"\\d+\"},
     * )
     */
    public function __invoke(int $siteId, string $locationId, int $categoryId)
    {
    }
}",
        );
    }

    #[test]
    fn single_number() {
        assert_rule(
            &ParamTypeFromRouteRequiredRegex::default(),
            "<?php

namespace Rector\\Symfony\\Tests\\CodeQuality\\Rector\\ClassMethod\\ParamTypeFromRouteRequiredRegexRector\\Fixture;

use Symfony\\Bundle\\FrameworkBundle\\Controller\\Controller;
use Symfony\\Component\\Routing\\Annotation\\Route;

final class SingleNumber extends Controller
{
    /**
     * @Route(
     *     requirements={\"number\"=\"\\d\"},
     * )
     */
    public function detailAction($number)
    {
    }
}",
            "<?php

namespace Rector\\Symfony\\Tests\\CodeQuality\\Rector\\ClassMethod\\ParamTypeFromRouteRequiredRegexRector\\Fixture;

use Symfony\\Bundle\\FrameworkBundle\\Controller\\Controller;
use Symfony\\Component\\Routing\\Annotation\\Route;

final class SingleNumber extends Controller
{
    /**
     * @Route(
     *     requirements={\"number\"=\"\\d\"},
     * )
     */
    public function detailAction(int $number)
    {
    }
}",
        );
    }

    #[test]
    fn with_fallback_value() {
        assert_rule(
            &ParamTypeFromRouteRequiredRegex::default(),
            "<?php

namespace Rector\\Symfony\\Tests\\CodeQuality\\Rector\\ClassMethod\\ParamTypeFromRouteRequiredRegexRector\\Fixture;

use Symfony\\Bundle\\FrameworkBundle\\Controller\\Controller;
use Symfony\\Component\\Routing\\Annotation\\Route;

final class WithFallbackValue extends Controller
{
    /**
     * @Route(
     *     requirements={\"isOn\"=\"(y|n)\"}
     * )
     */
    public function detailAction($isOn)
    {
    }
}",
            "<?php

namespace Rector\\Symfony\\Tests\\CodeQuality\\Rector\\ClassMethod\\ParamTypeFromRouteRequiredRegexRector\\Fixture;

use Symfony\\Bundle\\FrameworkBundle\\Controller\\Controller;
use Symfony\\Component\\Routing\\Annotation\\Route;

final class WithFallbackValue extends Controller
{
    /**
     * @Route(
     *     requirements={\"isOn\"=\"(y|n)\"}
     * )
     */
    public function detailAction(string $isOn)
    {
    }
}",
        );
    }

    #[test]
    fn with_route_attribute() {
        assert_rule(
            &ParamTypeFromRouteRequiredRegex::default(),
            "<?php

namespace Rector\\Symfony\\Tests\\CodeQuality\\Rector\\ClassMethod\\ParamTypeFromRouteRequiredRegexRector\\Fixture;

use Symfony\\Bundle\\FrameworkBundle\\Controller\\Controller;
use Symfony\\Component\\Routing\\Annotation\\Route;

final class WithRouteAttribute extends Controller
{
    #[Route(requirements: ['number' => '\\d+'])]
    public function detailAction($number)
    {
    }
}",
            "<?php

namespace Rector\\Symfony\\Tests\\CodeQuality\\Rector\\ClassMethod\\ParamTypeFromRouteRequiredRegexRector\\Fixture;

use Symfony\\Bundle\\FrameworkBundle\\Controller\\Controller;
use Symfony\\Component\\Routing\\Annotation\\Route;

final class WithRouteAttribute extends Controller
{
    #[Route(requirements: ['number' => '\\d+'])]
    public function detailAction(int $number)
    {
    }
}",
        );
    }

    #[test]
    fn skip_default_and_non_controller() {
        let source = "<?php

use Symfony\\Bundle\\FrameworkBundle\\Controller\\AbstractController;
use Symfony\\Component\\Routing\\Annotation\\Route;

final class SomeController extends AbstractController
{
    #[Route(requirements: ['page' => '\\d+'])]
    public function list($page = 1)
    {
    }
}

final class NotController
{
    #[Route(requirements: ['page' => '\\d+'])]
    public function list($page)
    {
    }
}";
        assert_rule(&ParamTypeFromRouteRequiredRegex::default(), source, source);
    }

    #[test]
    fn skip_attribute_route_class() {
        let source = "<?php

use Symfony\\Bundle\\FrameworkBundle\\Controller\\AbstractController;
use Symfony\\Component\\Routing\\Attribute\\Route;

final class SomeController extends AbstractController
{
    #[Route(requirements: ['objectId' => '[a-zA-Z0-9_-]+'])]
    public function exportAction($objectId)
    {
    }
}";
        assert_rule(&ParamTypeFromRouteRequiredRegex::default(), source, source);
    }
}
