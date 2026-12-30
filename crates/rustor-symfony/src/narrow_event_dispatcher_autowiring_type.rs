//! Retypes an autowired EventDispatcherInterface of the component, deprecated in Symfony 8.2, to the contracts one
//! when only dispatch() is called on it.

use std::collections::HashSet;

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::symfony::{NarrowedType, narrow_autowired_parameters};

/// Each deprecated type and the one it narrows to.
const NARROWED: &[(&str, NarrowedType)] = &[(
    "Symfony\\Component\\EventDispatcher\\EventDispatcherInterface",
    NarrowedType {
        new_type: "Symfony\\Contracts\\EventDispatcher\\EventDispatcherInterface",
        method: "dispatch",
    },
)];

/// Turns `__construct(private EventDispatcherInterface $dispatcher)` of the component into the
/// `\Symfony\Contracts\EventDispatcher\EventDispatcherInterface` contract.
pub struct NarrowEventDispatcherAutowiringType {
    enabled: bool,
}

impl NarrowEventDispatcherAutowiringType {
    pub fn new() -> Self {
        NarrowEventDispatcherAutowiringType { enabled: true }
    }

    /// Applies the rule only when the project's symfony/dependency-injection is proven 8.2 or later, like Rector's
    /// `ComposerPackageConstraint('symfony/dependency-injection', '>=8.2')`.
    pub fn for_dependency_injection(dependency_injection_82: bool) -> Self {
        NarrowEventDispatcherAutowiringType {
            enabled: dependency_injection_82,
        }
    }
}

impl Default for NarrowEventDispatcherAutowiringType {
    fn default() -> Self {
        Self::new()
    }
}

impl Rule for NarrowEventDispatcherAutowiringType {
    fn name(&self) -> &'static str {
        "narrow-event-dispatcher-autowiring-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if !self.enabled {
            return false;
        }
        narrow_autowired_parameters(context.arena, root, NARROWED, &HashSet::new());
        true
    }
}

#[cfg(test)]
mod tests {
    use super::NarrowEventDispatcherAutowiringType;
    use rustor_base::testing::assert_rule;

    #[test]
    fn narrows_a_promoted_property_only_dispatched_on() {
        assert_rule(
            &NarrowEventDispatcherAutowiringType::new(),
            "<?php
use Symfony\\Component\\EventDispatcher\\EventDispatcherInterface;
final class SomeService
{
    public function __construct(
        private readonly EventDispatcherInterface $eventDispatcher
    ) {
    }

    public function run(object $event): void
    {
        $this->eventDispatcher->dispatch($event);
    }
}",
            "<?php
use Symfony\\Component\\EventDispatcher\\EventDispatcherInterface;
final class SomeService
{
    public function __construct(
        private readonly \\Symfony\\Contracts\\EventDispatcher\\EventDispatcherInterface $eventDispatcher
    ) {
    }

    public function run(object $event): void
    {
        $this->eventDispatcher->dispatch($event);
    }
}",
        );
    }

    #[test]
    fn leaves_a_project_below_dependency_injection_8_2_untouched() {
        let source = "<?php
use Symfony\\Component\\EventDispatcher\\EventDispatcherInterface;
final class SomeService
{
    public function __construct(
        private readonly EventDispatcherInterface $eventDispatcher
    ) {
    }

    public function run(object $event): void
    {
        $this->eventDispatcher->dispatch($event);
    }
}";
        assert_rule(
            &NarrowEventDispatcherAutowiringType::for_dependency_injection(false),
            source,
            source,
        );
    }

    #[test]
    fn narrows_a_plain_constructor_parameter() {
        assert_rule(
            &NarrowEventDispatcherAutowiringType::new(),
            "<?php
use Symfony\\Component\\EventDispatcher\\EventDispatcherInterface;
final class SomeService
{
    public function __construct(EventDispatcherInterface $eventDispatcher)
    {
        $eventDispatcher->dispatch(new \\stdClass());
    }
}",
            "<?php
use Symfony\\Component\\EventDispatcher\\EventDispatcherInterface;
final class SomeService
{
    public function __construct(\\Symfony\\Contracts\\EventDispatcher\\EventDispatcherInterface $eventDispatcher)
    {
        $eventDispatcher->dispatch(new \\stdClass());
    }
}",
        );
    }

    #[test]
    fn leaves_a_dispatcher_with_another_method_called_untouched() {
        let source = "<?php
use Symfony\\Component\\EventDispatcher\\EventDispatcherInterface;
final class SomeService
{
    public function __construct(private EventDispatcherInterface $eventDispatcher)
    {
    }

    public function run(object $event): void
    {
        $this->eventDispatcher->dispatch($event);
        $this->eventDispatcher->getListeners();
    }
}";
        assert_rule(&NarrowEventDispatcherAutowiringType::new(), source, source);
    }

    #[test]
    fn leaves_a_dispatcher_assigned_to_a_property_untouched() {
        let source = "<?php
use Symfony\\Component\\EventDispatcher\\EventDispatcherInterface;
final class SomeService
{
    private EventDispatcherInterface $eventDispatcher;

    public function __construct(EventDispatcherInterface $eventDispatcher)
    {
        $this->eventDispatcher = $eventDispatcher;
    }
}";
        assert_rule(&NarrowEventDispatcherAutowiringType::new(), source, source);
    }

    #[test]
    fn leaves_a_protected_promoted_property_untouched() {
        let source = "<?php
use Symfony\\Component\\EventDispatcher\\EventDispatcherInterface;
class SomeService
{
    public function __construct(protected EventDispatcherInterface $eventDispatcher)
    {
    }

    public function run(object $event): void
    {
        $this->eventDispatcher->dispatch($event);
    }
}";
        assert_rule(&NarrowEventDispatcherAutowiringType::new(), source, source);
    }

    #[test]
    fn leaves_a_parameter_with_an_autowire_attribute_untouched() {
        let source = "<?php
use Symfony\\Component\\DependencyInjection\\Attribute\\Autowire;
use Symfony\\Component\\EventDispatcher\\EventDispatcherInterface;
final class SomeService
{
    public function __construct(#[Autowire(service: 'event_dispatcher')] private EventDispatcherInterface $eventDispatcher)
    {
    }
}";
        assert_rule(&NarrowEventDispatcherAutowiringType::new(), source, source);
    }

    #[test]
    fn leaves_a_class_reading_a_property_by_a_computed_name_untouched() {
        let source = "<?php
use Symfony\\Component\\EventDispatcher\\EventDispatcherInterface;
final class SomeService
{
    public function __construct(private EventDispatcherInterface $eventDispatcher)
    {
    }

    public function get(string $name): object
    {
        return $this->{$name};
    }
}";
        assert_rule(&NarrowEventDispatcherAutowiringType::new(), source, source);
    }

    #[test]
    fn leaves_a_parameter_captured_by_compact_untouched() {
        let source = "<?php
use Symfony\\Component\\EventDispatcher\\EventDispatcherInterface;
final class SomeService
{
    public function __construct(EventDispatcherInterface $eventDispatcher)
    {
        $eventDispatcher->dispatch(new \\stdClass());
        register(compact('eventDispatcher'));
    }
}";
        assert_rule(&NarrowEventDispatcherAutowiringType::new(), source, source);
    }
}
