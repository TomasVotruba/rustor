//! Moves `$this->get(SomeType::class)` in controllers to constructor injection - port of rector-symfony's
//! ControllerGetByTypeToConstructorInjectionRector.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::objecttype::Resolver;
use rustor_base::rule::internal::propertyinit::has_modifier;
use rustor_base::rule::internal::symfony::{class_type_dependency, each_class, each_class_mut, inject_container_gets};

const CONTROLLER: &str = "Symfony\\Bundle\\FrameworkBundle\\Controller\\Controller";

/// Turns a container lookup by type in a final Controller into a promoted constructor property.
#[derive(Default)]
pub struct ControllerGetByTypeToConstructorInjection {
    class_registry: Option<Arc<Registry>>,
    php_version: Option<Version>,
}

impl ControllerGetByTypeToConstructorInjection {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves ancestors declared in other files and writes properties the target PHP version supports.
    pub fn with_version(class_registry: Arc<Registry>, php_version: Option<Version>) -> Self {
        ControllerGetByTypeToConstructorInjection {
            class_registry: Some(class_registry),
            php_version,
        }
    }
}

impl Rule for ControllerGetByTypeToConstructorInjection {
    fn name(&self) -> &'static str {
        "controller-get-by-type-to-constructor-injection"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut picked = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            each_class(tree, &mut |class, class_name| {
                if has_modifier(class.modifiers.as_deref(), "final") && resolver.is_subtype(class_name, CONTROLLER) {
                    picked.insert(std::ptr::from_ref(&class.attributes) as usize);
                }
            });
        }
        if picked.is_empty() {
            return false;
        }
        each_class_mut(root, &mut |class, _| {
            if picked.contains(&(std::ptr::from_ref(&class.attributes) as usize)) {
                inject_container_gets(arena, class, &class_type_dependency, self.php_version);
            }
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::ControllerGetByTypeToConstructorInjection;
    use rustor_base::testing::assert_rule;

    /// leaves a lookup on another object untouched
    #[test]
    fn leaves_a_lookup_on_another_object_untouched() {
        assert_rule(
            &ControllerGetByTypeToConstructorInjection::new(),
            "<?php
namespace App;

use Symfony\\Bundle\\FrameworkBundle\\Controller\\Controller;

final class SomeController extends Controller
{
    public function configure()
    {
        $someType = $this->some->get(SomeService::class);
    }
}",
            "<?php
namespace App;

use Symfony\\Bundle\\FrameworkBundle\\Controller\\Controller;

final class SomeController extends Controller
{
    public function configure()
    {
        $someType = $this->some->get(SomeService::class);
    }
}",
        );
    }

    /// leaves a class that is no controller untouched
    #[test]
    fn leaves_a_class_that_is_no_controller_untouched() {
        assert_rule(
            &ControllerGetByTypeToConstructorInjection::new(),
            "<?php
namespace App;

final class SomeController
{
    public function configure()
    {
        $someType = $this->get(SomeService::class);
    }
}",
            "<?php
namespace App;

final class SomeController
{
    public function configure()
    {
        $someType = $this->get(SomeService::class);
    }
}",
        );
    }

    /// leaves a taken property name untouched
    #[test]
    fn leaves_a_taken_property_name_untouched() {
        assert_rule(
            &ControllerGetByTypeToConstructorInjection::new(),
            "<?php
namespace App;

use Symfony\\Bundle\\FrameworkBundle\\Controller\\Controller;

final class SomeController extends Controller
{
    private $someService;

    public function configure()
    {
        $someType = $this->get(SomeService::class);
    }
}",
            "<?php
namespace App;

use Symfony\\Bundle\\FrameworkBundle\\Controller\\Controller;

final class SomeController extends Controller
{
    private $someService;

    public function configure()
    {
        $someType = $this->get(SomeService::class);
    }
}",
        );
    }
}
