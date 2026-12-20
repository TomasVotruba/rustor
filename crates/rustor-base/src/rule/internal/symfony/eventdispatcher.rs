//! Tells event dispatchers.

use php_parser::ast::Node;

use super::objecttype::is_instance_of_across_assignments;
use crate::rule::internal::scope::Scope;
use crate::rule::internal::types::Types;

/// The dispatcher interface of symfony/contracts.
pub const CONTRACTS_EVENT_DISPATCHER: &str = "Symfony\\Contracts\\EventDispatcher\\EventDispatcherInterface";

/// The symfony/event-dispatcher types implementing the contracts interface, which a scan of the project does not
/// see.
const EVENT_DISPATCHERS: &[&str] = &[
    CONTRACTS_EVENT_DISPATCHER,
    "Symfony\\Component\\EventDispatcher\\EventDispatcherInterface",
    "Symfony\\Component\\EventDispatcher\\EventDispatcher",
    "Symfony\\Component\\EventDispatcher\\ImmutableEventDispatcher",
    "Symfony\\Component\\EventDispatcher\\Debug\\TraceableEventDispatcher",
];

/// Whether expr is proven a contracts event dispatcher.
pub fn is_event_dispatcher<'t, 'a>(resolver: &Types<'_>, expr: &Node<'_>, scope: &Scope<'t, 'a>) -> bool {
    is_instance_of_across_assignments(resolver, expr, scope, EVENT_DISPATCHERS)
}
