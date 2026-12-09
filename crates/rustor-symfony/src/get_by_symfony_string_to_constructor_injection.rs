//! Moves `$this->get('validator')` and the other well-known Symfony service ids in commands and controllers to
//! constructor injection - port of rector-symfony's GetBySymfonyStringToConstructorInjectionRector.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::objecttype::Resolver;
use rustor_base::rule::internal::symfony::{
    Dependency, each_class, each_class_mut, inject_container_gets, service_property_name, string_or_class_value,
};

const CONTAINER_AWARE_COMMAND: &str = "Symfony\\Bundle\\FrameworkBundle\\Command\\ContainerAwareCommand";
const CONTROLLER: &str = "Symfony\\Bundle\\FrameworkBundle\\Controller\\Controller";

const SERVICE_TYPES: &[(&str, &str)] = &[
    (
        "validator",
        "Symfony\\Component\\Validator\\Validator\\ValidatorInterface",
    ),
    (
        "event_dispatcher",
        "Symfony\\Contracts\\EventDispatcher\\EventDispatcherInterface",
    ),
    ("logger", "Psr\\Log\\LoggerInterface"),
    ("jms_serializer", "JMS\\Serializer\\SerializerInterface"),
    ("translator", "Symfony\\Contracts\\Translation\\TranslatorInterface"),
    (
        "session",
        "Symfony\\Component\\HttpFoundation\\Session\\SessionInterface",
    ),
    (
        "security.token_storage",
        "Symfony\\Component\\Security\\Core\\Authentication\\Token\\Storage\\TokenStorageInterface",
    ),
    ("router", "Symfony\\Component\\Routing\\RouterInterface"),
    ("request_stack", "Symfony\\Component\\HttpFoundation\\RequestStack"),
    ("http_kernel", "Symfony\\Component\\HttpKernel\\HttpKernelInterface"),
    ("serializer", "Symfony\\Component\\Serializer\\SerializerInterface"),
    (
        "security.authorization_checker",
        "Symfony\\Component\\Security\\Core\\Authorization\\AuthorizationCheckerInterface",
    ),
    ("templating", "Symfony\\Component\\Templating\\EngineInterface"),
    ("twig", "Twig\\Environment"),
    ("doctrine", "Doctrine\\Persistence\\ManagerRegistry"),
    ("form.factory", "Symfony\\Component\\Form\\FormFactoryInterface"),
    (
        "security.csrf.token_manager",
        "Symfony\\Component\\Security\\Core\\Authorization\\CsrfTokenManagerInterface",
    ),
    (
        "parameter_bag",
        "Symfony\\Component\\DependencyInjection\\ParameterBag\\ContainerBagInterface",
    ),
    ("message_bus", "Symfony\\Component\\Messenger\\MessageBusInterface"),
    (
        "messenger.default_bus",
        "Symfony\\Component\\Messenger\\MessageBusInterface",
    ),
];

/// Turns a container lookup of a well-known service id in a ContainerAwareCommand or Controller into an injected
/// property.
#[derive(Default)]
pub struct GetBySymfonyStringToConstructorInjection {
    class_registry: Option<Arc<Registry>>,
    php_version: Option<Version>,
}

impl GetBySymfonyStringToConstructorInjection {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves ancestors declared in other files and writes properties the target PHP version supports.
    pub fn with_version(class_registry: Arc<Registry>, php_version: Option<Version>) -> Self {
        GetBySymfonyStringToConstructorInjection {
            class_registry: Some(class_registry),
            php_version,
        }
    }
}

impl Rule for GetBySymfonyStringToConstructorInjection {
    fn name(&self) -> &'static str {
        "get-by-symfony-string-to-constructor-injection"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut picked = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            each_class(tree, &mut |class, class_name| {
                if resolver.is_subtype(class_name, CONTAINER_AWARE_COMMAND)
                    || resolver.is_subtype(class_name, CONTROLLER)
                {
                    picked.insert(std::ptr::from_ref(&class.attributes) as usize);
                }
            });
        }
        if picked.is_empty() {
            return false;
        }
        each_class_mut(root, &mut |class, _| {
            if picked.contains(&(std::ptr::from_ref(&class.attributes) as usize)) {
                inject_container_gets(arena, class, &service_dependency, self.php_version);
            }
        });
        true
    }
}

fn service_dependency(argument: &Node<'_>) -> Option<Dependency> {
    if !matches!(argument, Node::ScalarString(_)) {
        return None;
    }
    let service_id = string_or_class_value(argument)?;
    let (_, class_name) = SERVICE_TYPES.iter().find(|(id, _)| *id == service_id)?;
    Some(Dependency {
        property_name: service_property_name(class_name),
        class_name: (*class_name).to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::GetBySymfonyStringToConstructorInjection;
    use rustor_base::testing::assert_rule;

    /// prefers a required setter
    #[test]
    fn prefers_a_required_setter() {
        assert_rule(
            &GetBySymfonyStringToConstructorInjection::new(),
            r#"<?php
namespace App;

use Psr\EventDispatcher\EventDispatcherInterface;
use Symfony\Bundle\FrameworkBundle\Controller\Controller;

class PreferRequiredSetter extends Controller
{
    private EventDispatcherInterface $eventDispatcher;

    /**
     * @required
     */
    public function autowire(
        EventDispatcherInterface $eventDispatcher
    ) {
        $this->eventDispatcher = $eventDispatcher;
    }

    public function configure()
    {
        $someType = $this->get('validator');
    }
}"#,
            r#"<?php
namespace App;

use Psr\EventDispatcher\EventDispatcherInterface;
use Symfony\Bundle\FrameworkBundle\Controller\Controller;

class PreferRequiredSetter extends Controller
{
    private EventDispatcherInterface $eventDispatcher;
    private \Symfony\Component\Validator\Validator\ValidatorInterface $validator;

    /**
     * @required
     */
    public function autowire(
        EventDispatcherInterface $eventDispatcher, \Symfony\Component\Validator\Validator\ValidatorInterface $validator
    ) {
        $this->eventDispatcher = $eventDispatcher;
        $this->validator = $validator;
    }

    public function configure()
    {
        $someType = $this->validator;
    }
}"#,
        );
    }

    /// appends to a constructor with a trailing comma
    #[test]
    fn appends_to_a_constructor_with_a_trailing_comma() {
        assert_rule(
            &GetBySymfonyStringToConstructorInjection::new(),
            r#"<?php
namespace App;

use Symfony\Bundle\FrameworkBundle\Controller\Controller;
use Symfony\Contracts\EventDispatcher\EventDispatcherInterface;

final class StickWithConstructor extends Controller
{
    public function __construct(
        private readonly EventDispatcherInterface $eventDispatcher,
    ) {
    }

    public function configure()
    {
        $someType = $this->get('validator');
    }
}"#,
            r#"<?php
namespace App;

use Symfony\Bundle\FrameworkBundle\Controller\Controller;
use Symfony\Contracts\EventDispatcher\EventDispatcherInterface;

final class StickWithConstructor extends Controller
{
    public function __construct(
        private readonly EventDispatcherInterface $eventDispatcher, private readonly \Symfony\Component\Validator\Validator\ValidatorInterface $validator,
    ) {
    }

    public function configure()
    {
        $someType = $this->validator;
    }
}"#,
        );
    }

    /// leaves an unknown service id untouched
    #[test]
    fn leaves_an_unknown_service_id_untouched() {
        assert_rule(
            &GetBySymfonyStringToConstructorInjection::new(),
            r#"<?php
namespace App;

use Symfony\Bundle\FrameworkBundle\Controller\Controller;

final class SomeController extends Controller
{
    public function configure()
    {
        $someType = $this->get('app.some_service');
    }
}"#,
            r#"<?php
namespace App;

use Symfony\Bundle\FrameworkBundle\Controller\Controller;

final class SomeController extends Controller
{
    public function configure()
    {
        $someType = $this->get('app.some_service');
    }
}"#,
        );
    }
}
