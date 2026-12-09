//! Turns an event listener the Symfony container registers into an event subscriber.
//!
//! A class the container XML tags `kernel.event_listener` is renamed from `SomeListener` to `SomeEventSubscriber`,
//! implements EventSubscriberInterface and gets getSubscribedEvents() listing each tagged event with its method and
//! priority. An event with several listener methods is written in the `[['first'], ['second', 10]]` shape, a tag
//! without a method gets the method Symfony derives, falling back to `__invoke()`, and a class already declaring
//! getSubscribedEvents() is left alone.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Arena, Node, StmtClass, Vec as ArenaVec};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classmember::{methods, parse_members};
use rustor_base::rule::internal::localcallee;
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, has_attribute, has_modifier};
use rustor_base::rule::internal::phpunit::quoted_string;
use rustor_base::rule::internal::symfony::{
    EVENT_SUBSCRIBER_INTERFACE, each_class_mut, implements_directly, member_indent,
};
use rustor_base::rule::internal::tokens;
use rustor_base::servicemap::{ServiceMap, Tag};

const EVENT_LISTENER_TAG: &str = "kernel.event_listener";

const LISTENER_ATTRIBUTES: &[&str] = &[
    "Symfony\\Component\\EventDispatcher\\Attribute\\AsEventListener",
    "Symfony\\Component\\Workflow\\Attribute\\AsAnnounceListener",
    "Symfony\\Component\\Workflow\\Attribute\\AsCompletedListener",
    "Symfony\\Component\\Workflow\\Attribute\\AsEnterListener",
    "Symfony\\Component\\Workflow\\Attribute\\AsEnteredListener",
    "Symfony\\Component\\Workflow\\Attribute\\AsGuardListener",
    "Symfony\\Component\\Workflow\\Attribute\\AsLeaveListener",
    "Symfony\\Component\\Workflow\\Attribute\\AsTransitionListener",
];

const EVENT_CONSTANTS: &[(&str, &str)] = &[
    (
        "kernel.request",
        "Symfony\\Component\\HttpKernel\\KernelEvents::REQUEST",
    ),
    (
        "kernel.exception",
        "Symfony\\Component\\HttpKernel\\KernelEvents::EXCEPTION",
    ),
    ("kernel.view", "Symfony\\Component\\HttpKernel\\KernelEvents::VIEW"),
    (
        "kernel.controller",
        "Symfony\\Component\\HttpKernel\\KernelEvents::CONTROLLER",
    ),
    (
        "kernel.controller_arguments",
        "Symfony\\Component\\HttpKernel\\KernelEvents::CONTROLLER_ARGUMENTS",
    ),
    (
        "kernel.response",
        "Symfony\\Component\\HttpKernel\\KernelEvents::RESPONSE",
    ),
    (
        "kernel.terminate",
        "Symfony\\Component\\HttpKernel\\KernelEvents::TERMINATE",
    ),
    (
        "kernel.finish_request",
        "Symfony\\Component\\HttpKernel\\KernelEvents::FINISH_REQUEST",
    ),
    ("console.command", "Symfony\\Component\\Console\\ConsoleEvents::COMMAND"),
    (
        "console.terminate",
        "Symfony\\Component\\Console\\ConsoleEvents::TERMINATE",
    ),
    ("console.error", "Symfony\\Component\\Console\\ConsoleEvents::ERROR"),
];

/// Turns the tagged listeners into subscribers.
pub struct EventListenerToEventSubscriber {
    php_version: Option<Version>,
    registry: Option<Arc<Registry>>,
    service_map: Option<Arc<ServiceMap>>,
}

impl EventListenerToEventSubscriber {
    /// Reads the listeners from the Symfony container, and event classes declared in other files; no service map
    /// changes nothing.
    pub fn new(
        php_version: Option<Version>,
        registry: Option<Arc<Registry>>,
        service_map: Option<Arc<ServiceMap>>,
    ) -> Self {
        EventListenerToEventSubscriber {
            php_version,
            registry,
            service_map,
        }
    }
}

/// One `kernel.event_listener` tag of a service.
struct Listener {
    method: String,
    priority: i64,
}

/// The tagged events of a class in container order.
#[derive(Default)]
struct Events {
    names: Vec<String>,
    listeners: HashMap<String, Vec<Listener>>,
}

impl Rule for EventListenerToEventSubscriber {
    fn name(&self) -> &'static str {
        "event-listener-to-event-subscriber"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let events_by_class = self.events_by_class();
        if events_by_class.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        each_class_mut(root, &mut |class, class_name| {
            if should_skip(class) {
                return;
            }
            if let Some(class_events) = events_by_class.get(&class_name.to_lowercase()) {
                changed |= self.refactor(arena, class, class_events);
            }
        });
        changed
    }
}

impl EventListenerToEventSubscriber {
    fn events_by_class(&self) -> HashMap<String, Events> {
        let mut events_by_class: HashMap<String, Events> = HashMap::new();
        let Some(service_map) = self.service_map.as_deref() else {
            return events_by_class;
        };
        for service in service_map.services_by_tag(EVENT_LISTENER_TAG) {
            let class = service.class.strip_prefix('\\').unwrap_or(&service.class);
            if class.is_empty() || is_symfony_family(class) {
                continue;
            }
            let class_events = events_by_class.entry(class.to_lowercase()).or_default();
            for tag in &service.tags {
                if tag.name != EVENT_LISTENER_TAG {
                    continue;
                }
                let (event, method, priority) = tag_data(tag);
                if !class_events.listeners.contains_key(&event) {
                    class_events.names.push(event.clone());
                }
                class_events
                    .listeners
                    .entry(event)
                    .or_default()
                    .push(Listener { method, priority });
            }
        }
        events_by_class
    }

    fn refactor<'a>(&self, arena: &'a Arena, class: &mut StmtClass<'a>, class_events: &Events) -> bool {
        let Some(items) = self.event_items(class, class_events) else {
            return false;
        };
        let indent = member_indent(class);
        let return_type = match &self.php_version {
            Some(version) if version.less(&Version::new(7, 0)) => "",
            _ => ": array",
        };
        let code = format!(
            "\n{indent}/**\n{indent} * @return array<string, mixed>\n{indent} */\n{indent}public static function \
             getSubscribedEvents(){return_type}\n{indent}{{\n{indent}    return [{items}];\n{indent}}}"
        );
        let Some(mut members) = parse_members(arena, &code) else {
            return false;
        };
        if members.len() != 1 {
            return false;
        }
        let Some(Node::Identifier(identifier)) = class.name.as_mut() else {
            return false;
        };
        let Some(member) = members.pop() else {
            return false;
        };

        let name = String::from_utf8_lossy(identifier.value.unwrap_or_default()).into_owned();
        let short_name = format!("{}EventSubscriber", name.strip_suffix("Listener").unwrap_or(&name));
        let value: &'a str = arena.alloc_str(&short_name);
        identifier.value = Some(value.as_bytes());
        if let Some(token) = identifier.identifier_tkn {
            identifier.identifier_tkn = Some(tokens::with_value(arena, token, &short_name));
        }
        add_implements(arena, class);
        class.stmts.get_or_insert_with(|| ArenaVec::new_in(arena)).push(member);
        true
    }

    fn event_items(&self, class: &StmtClass<'_>, class_events: &Events) -> Option<String> {
        let mut items = Vec::with_capacity(class_events.names.len());
        for event in &class_events.names {
            let listeners = class_events.listeners.get(event)?;
            let mut values = Vec::with_capacity(listeners.len());
            for listener in listeners {
                values.push(listener_value(class, event, listener, listeners.len() > 1)?);
            }
            let value = if values.len() > 1 {
                format!("[{}]", values.join(", "))
            } else {
                values.first()?.clone()
            };
            items.push(format!("{} => {value}", self.event_key(event)));
        }
        Some(items.join(", "))
    }

    /// Writes the event as `\EventClass::class`, a KernelEvents or ConsoleEvents constant, or the plain name.
    fn event_key(&self, event: &str) -> String {
        if self.registry.as_ref().is_some_and(|registry| registry.is_unique(event)) {
            return format!("\\{event}::class");
        }
        if let Some((_, constant)) = EVENT_CONSTANTS.iter().find(|(name, _)| *name == event) {
            return format!("\\{constant}");
        }
        quoted_string(event)
    }
}

/// Whether the class is one of the framework's own listeners, left alone: it starts with Symfony, Sensio or
/// Doctrine as a whole word.
fn is_symfony_family(class: &str) -> bool {
    ["Symfony", "Sensio", "Doctrine"].iter().any(|prefix| {
        class
            .strip_prefix(prefix)
            .is_some_and(|rest| !rest.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_'))
    })
}

fn tag_data(tag: &Tag) -> (String, String, i64) {
    let mut event = String::new();
    let mut method = String::new();
    let mut priority = 0;
    for attribute in &tag.data {
        match attribute.name.as_str() {
            "event" => event = attribute.value.clone(),
            "method" => method = attribute.value.clone(),
            "priority" => priority = parse_int(attribute.value.trim()),
            _ => {}
        }
    }
    (event, method, priority)
}

/// Reads the whole text as a decimal integer, 0 when it is not one, as Go's strconv.Atoi with its error ignored.
fn parse_int(text: &str) -> i64 {
    text.parse().unwrap_or(0)
}

fn should_skip(class: &StmtClass<'_>) -> bool {
    if implements_directly(class, EVENT_SUBSCRIBER_INTERFACE) {
        return true;
    }
    if localcallee::method(class, "getSubscribedEvents").is_some() {
        return true;
    }
    let class_groups = class.attr_groups.as_deref().unwrap_or_default();
    if LISTENER_ATTRIBUTES
        .iter()
        .any(|attribute| has_attribute(class_groups, attribute))
    {
        return true;
    }
    methods(class).iter().any(|method| {
        if has_modifier(method, "private") || has_modifier(method, "protected") {
            return false;
        }
        let groups = method.attr_groups.as_deref().unwrap_or_default();
        LISTENER_ATTRIBUTES
            .iter()
            .any(|attribute| has_attribute(groups, attribute))
    })
}

/// Writes `'method'`, or `['method', priority]` for a priority or when wrapped is asked for.
fn listener_value(class: &StmtClass<'_>, event: &str, listener: &Listener, wrapped: bool) -> Option<String> {
    let method = listener_method(class, event, &listener.method)?;
    let quoted = quoted_string(&method);
    if listener.priority != 0 {
        return Some(format!("[{quoted}, {}]", listener.priority));
    }
    if wrapped {
        return Some(format!("[{quoted}]"));
    }
    Some(quoted)
}

/// The tag's method, or the one Symfony derives from the event name, `__invoke` when the class lacks it but is
/// invokable. A class whose parent may declare the derived method is declined.
fn listener_method(class: &StmtClass<'_>, event: &str, method: &str) -> Option<String> {
    if !method.is_empty() {
        return Some(method.to_string());
    }
    let derived = format!("on{}", derived_method(event));
    if localcallee::method(class, &derived).is_some() {
        return Some(derived);
    }
    if localcallee::method(class, "__invoke").is_some() {
        return class.extends.is_none().then(|| "__invoke".to_string());
    }
    Some(derived)
}

/// Upper-cases each letter that starts the event name or follows a non-alphanumeric character, then drops every
/// non-alphanumeric character, as Symfony's RegisterListenersPass does.
fn derived_method(event: &str) -> String {
    let mut derived = String::with_capacity(event.len());
    let mut after_separator = true;
    for character in event.chars() {
        if character.is_ascii_alphanumeric() {
            if after_separator && character.is_ascii_alphabetic() {
                derived.push(character.to_ascii_uppercase());
            } else {
                derived.push(character);
            }
            after_separator = false;
        } else {
            after_separator = true;
        }
    }
    derived
}

/// Lists `\...\EventSubscriberInterface` last in the implements clause, opening the clause when the class has none.
fn add_implements<'a>(arena: &'a Arena, class: &mut StmtClass<'a>) {
    let space = tokens::whitespace(arena, " ");
    let subscriber = fully_qualified_name(arena, EVENT_SUBSCRIBER_INTERFACE, space);
    match class.implements.as_mut() {
        Some(implements) if !implements.is_empty() => {
            class
                .implements_separator_tkns
                .get_or_insert_with(|| ArenaVec::new_in(arena))
                .push(tokens::char_token(arena, b','));
            implements.push(subscriber);
        }
        _ => {
            class.implements_tkn = Some(tokens::with_trivia(
                arena,
                tokens::token(arena, TokenId::T_IMPLEMENTS, "implements"),
                space,
            ));
            let mut implements = ArenaVec::new_in(arena);
            implements.push(subscriber);
            class.implements = Some(implements);
            class.implements_separator_tkns = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::version::Version;

    use super::EventListenerToEventSubscriber;
    use rustor_base::servicemap::ServiceMap;
    use rustor_base::testing::assert_rule;

    const CONTAINER_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<container xmlns="http://symfony.com/schema/dic/services">
    <services>
        <service id="first_listener" class="App\SomeListener">
            <tag name="kernel.event_listener" event="some_event" method="methodToBeCalled"/>
            <tag name="kernel.event_listener" event="kernel.exception"/>
        </service>
        <service id="second_listener" class="App\MultipleMethods">
            <tag name="another_listener" event="unknown_event" method="unknownMethod"/>
            <tag name="kernel.event_listener" event="multi_event" method="callMe" priority="10"/>
            <tag name="kernel.event_listener" event="multi_event" method="meToo"/>
        </service>
        <service id="invokable_listener" class="App\InvokableListener">
            <tag name="kernel.event_listener" event="kernel.controller_arguments"/>
            <tag name="kernel.event_listener" event="order.placed"/>
        </service>
        <service id="attribute_listener" class="App\AttributeListener">
            <tag name="kernel.event_listener" event="some_event" method="run"/>
        </service>
        <service id="subscribed_listener" class="App\SubscribedListener">
            <tag name="kernel.event_listener" event="some_event" method="run"/>
        </service>
        <service id="inheriting_listener" class="App\InheritingListener">
            <tag name="kernel.event_listener" event="order.placed"/>
        </service>
    </services>
</container>"#;

    fn rule(php_version: Option<Version>) -> EventListenerToEventSubscriber {
        let service_map = ServiceMap::parse(CONTAINER_XML).expect("parse the container");
        EventListenerToEventSubscriber::new(php_version, None, Some(Arc::new(service_map)))
    }

    fn check(source: &str, expected: &str) {
        assert_rule(&rule(None), source, expected);
    }

    #[test]
    fn apply_without_container() {
        let source = r#"<?php
namespace App;

class SomeListener
{
    public function methodToBeCalled()
    {
    }
}"#;
        assert_rule(&EventListenerToEventSubscriber::new(None, None, None), source, source);
    }

    #[test]
    fn turns_a_listener_into_a_subscriber() {
        check(
            r#"<?php
namespace App;

class SomeListener
{
    public function methodToBeCalled()
    {
    }
}"#,
            r#"<?php
namespace App;

class SomeEventSubscriber implements \Symfony\Component\EventDispatcher\EventSubscriberInterface
{
    public function methodToBeCalled()
    {
    }
    /**
     * @return array<string, mixed>
     */
    public static function getSubscribedEvents(): array
    {
        return ['some_event' => 'methodToBeCalled', \Symfony\Component\HttpKernel\KernelEvents::EXCEPTION => 'onKernelException'];
    }
}"#,
        );
    }

    #[test]
    fn lists_several_methods_of_one_event_each_in_its_own_array_with_no_return_type_before_php_7_0() {
        assert_rule(
            &rule(Some(Version::new(5, 6))),
            r#"<?php
namespace App;

class MultipleMethods implements \Countable
{
    public function callMe()
    {
    }
}"#,
            r#"<?php
namespace App;

class MultipleMethodsEventSubscriber implements \Countable, \Symfony\Component\EventDispatcher\EventSubscriberInterface
{
    public function callMe()
    {
    }
    /**
     * @return array<string, mixed>
     */
    public static function getSubscribedEvents()
    {
        return ['multi_event' => [['callMe', 10], ['meToo']]];
    }
}"#,
        );
    }

    #[test]
    fn derives_a_missing_method_as_symfony_does_falling_back_to_invoke() {
        check(
            r#"<?php
namespace App;

class InvokableListener
{
    public function onKernelControllerArguments()
    {
    }

    public function __invoke()
    {
    }
}"#,
            r#"<?php
namespace App;

class InvokableEventSubscriber implements \Symfony\Component\EventDispatcher\EventSubscriberInterface
{
    public function onKernelControllerArguments()
    {
    }

    public function __invoke()
    {
    }
    /**
     * @return array<string, mixed>
     */
    public static function getSubscribedEvents(): array
    {
        return [\Symfony\Component\HttpKernel\KernelEvents::CONTROLLER_ARGUMENTS => 'onKernelControllerArguments', 'order.placed' => '__invoke'];
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_listener_registered_by_attribute_a_subscriber_and_an_unknown_class() {
        check(
            r#"<?php
namespace App;

use Symfony\Component\EventDispatcher\Attribute\AsEventListener;

class AttributeListener
{
    #[AsEventListener]
    public function run()
    {
    }
}

class SubscribedListener
{
    public static function getSubscribedEvents(): array
    {
        return [];
    }
}

class UnknownListener
{
}"#,
            r#"<?php
namespace App;

use Symfony\Component\EventDispatcher\Attribute\AsEventListener;

class AttributeListener
{
    #[AsEventListener]
    public function run()
    {
    }
}

class SubscribedListener
{
    public static function getSubscribedEvents(): array
    {
        return [];
    }
}

class UnknownListener
{
}"#,
        );
    }

    #[test]
    fn leaves_an_invokable_listener_whose_parent_may_declare_the_derived_method() {
        check(
            r#"<?php
namespace App;

class InheritingListener extends BaseListener
{
    public function __invoke()
    {
    }
}"#,
            r#"<?php
namespace App;

class InheritingListener extends BaseListener
{
    public function __invoke()
    {
    }
}"#,
        );
    }
}
