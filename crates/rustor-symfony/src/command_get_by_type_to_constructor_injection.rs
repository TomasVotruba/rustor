//! Moves `$this->get(SomeType::class)` in commands to constructor injection - port of rector-symfony's
//! CommandGetByTypeToConstructorInjectionRector.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::objecttype::Resolver;
use rustor_base::rule::internal::propertyinit::has_modifier;
use rustor_base::rule::internal::symfony::{class_type_dependency, each_class, each_class_mut, inject_container_gets};

const CONTAINER_AWARE_COMMAND: &str = "Symfony\\Bundle\\FrameworkBundle\\Command\\ContainerAwareCommand";

/// Turns a container lookup by type in a non-abstract ContainerAwareCommand into a promoted constructor property,
/// keeping the parent constructor call.
#[derive(Default)]
pub struct CommandGetByTypeToConstructorInjection {
    class_registry: Option<Arc<Registry>>,
    php_version: Option<Version>,
}

impl CommandGetByTypeToConstructorInjection {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves ancestors declared in other files and writes properties the target PHP version supports.
    pub fn with_version(class_registry: Arc<Registry>, php_version: Option<Version>) -> Self {
        CommandGetByTypeToConstructorInjection {
            class_registry: Some(class_registry),
            php_version,
        }
    }
}

impl Rule for CommandGetByTypeToConstructorInjection {
    fn name(&self) -> &'static str {
        "command-get-by-type-to-constructor-injection"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut picked = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            each_class(tree, &mut |class, class_name| {
                if !has_modifier(class.modifiers.as_deref(), "abstract")
                    && resolver.is_subtype(class_name, CONTAINER_AWARE_COMMAND)
                {
                    picked.insert(std::ptr::from_ref(&class.attributes) as usize);
                }
            });
        }
        if picked.is_empty() {
            return false;
        }
        each_class_mut(root, &mut |class, _| {
            if !picked.contains(&(std::ptr::from_ref(&class.attributes) as usize)) {
                return;
            }
            if let Some(injection) = inject_container_gets(arena, class, &class_type_dependency, self.php_version) {
                injection.add_parent_constructor_call(arena, class);
            }
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::CommandGetByTypeToConstructorInjection;
    use rustor_base::testing::assert_rule;

    /// adds the service to the existing constructor
    #[test]
    fn adds_the_service_to_the_existing_constructor() {
        assert_rule(
            &CommandGetByTypeToConstructorInjection::new(),
            "<?php
namespace App;

use Symfony\\Bundle\\FrameworkBundle\\Command\\ContainerAwareCommand;

final class SomeCommand extends ContainerAwareCommand
{
    private string $value;

    public function __construct()
    {
        $this->value = 'some';
        parent::__construct();
    }

    public function configure()
    {
        $someType = $this->get(SomeService::class);
    }
}",
            "<?php
namespace App;

use Symfony\\Bundle\\FrameworkBundle\\Command\\ContainerAwareCommand;

final class SomeCommand extends ContainerAwareCommand
{
    private string $value;

    public function __construct(private readonly \\App\\SomeService $someService)
    {
        $this->value = 'some';
        parent::__construct();
    }

    public function configure()
    {
        $someType = $this->someService;
    }
}",
        );
    }

    /// leaves an abstract command untouched
    #[test]
    fn leaves_an_abstract_command_untouched() {
        assert_rule(
            &CommandGetByTypeToConstructorInjection::new(),
            "<?php
namespace App;

use Symfony\\Bundle\\FrameworkBundle\\Command\\ContainerAwareCommand;

abstract class SomeCommand extends ContainerAwareCommand
{
    public function configure()
    {
        $someType = $this->get(SomeService::class);
    }
}",
            "<?php
namespace App;

use Symfony\\Bundle\\FrameworkBundle\\Command\\ContainerAwareCommand;

abstract class SomeCommand extends ContainerAwareCommand
{
    public function configure()
    {
        $someType = $this->get(SomeService::class);
    }
}",
        );
    }

    /// leaves a command with a project parent untouched
    #[test]
    fn leaves_a_command_with_a_project_parent_untouched() {
        assert_rule(
            &CommandGetByTypeToConstructorInjection::new(),
            "<?php
namespace App;

use Symfony\\Bundle\\FrameworkBundle\\Command\\ContainerAwareCommand;

abstract class AbstractCommand extends ContainerAwareCommand
{
    public function __construct(private Logger $logger)
    {
        parent::__construct();
    }
}

final class SomeCommand extends AbstractCommand
{
    public function configure()
    {
        $someType = $this->get(SomeService::class);
    }
}",
            "<?php
namespace App;

use Symfony\\Bundle\\FrameworkBundle\\Command\\ContainerAwareCommand;

abstract class AbstractCommand extends ContainerAwareCommand
{
    public function __construct(private Logger $logger)
    {
        parent::__construct();
    }
}

final class SomeCommand extends AbstractCommand
{
    public function configure()
    {
        $someType = $this->get(SomeService::class);
    }
}",
        );
    }
}
