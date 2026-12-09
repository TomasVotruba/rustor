//! Turns an event subscriber into listener methods carrying `#[AsEventListener]`.
//!
//! Each event getSubscribedEvents() maps to a method becomes an attribute on that method, then getSubscribedEvents()
//! and the EventSubscriberInterface go. Form events, registered by hand, are left alone. Only FrameworkBundle
//! registers the attribute, so the rule runs only for a project requiring symfony/framework-bundle. A subscriber the
//! project instantiates or extends is kept, and so is a base class: an abstract one, or a non-final one with a
//! protected property or method.

use std::sync::Arc;

use php_parser::ast::{ExprArrayItem, ExprClassConstFetch, Node, StmtClass};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::string_value;
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::doctrineannotation::{append_groups, parse_attribute};
use rustor_base::rule::internal::methodreturn::file_registry;
use rustor_base::rule::internal::nodeutil::{has_attribute, identifier_name};
use rustor_base::rule::internal::nodewalk::{remove_statements, token_text};
use rustor_base::rule::internal::paramremove::remove_items;
use rustor_base::rule::internal::privatize::has_modifier;
use rustor_base::rule::internal::symfony::{EVENT_SUBSCRIBER_INTERFACE, array_items, each_class_mut};

const AS_EVENT_LISTENER: &str = "Symfony\\Component\\EventDispatcher\\Attribute\\AsEventListener";
const FORM_EVENTS: &str = "Symfony\\Component\\Form\\FormEvents";
const FORM_EVENT_PREFIX: &str = "Symfony\\Component\\Form\\Event\\";

/// Converts the subscribers.
pub struct EventSubscriberToAttribute {
    framework_bundle: bool,
    class_registry: Option<Arc<Registry>>,
}

impl EventSubscriberToAttribute {
    /// Converts subscribers when framework_bundle tells the project requires symfony/framework-bundle.
    pub fn new(framework_bundle: bool) -> Self {
        EventSubscriberToAttribute {
            framework_bundle,
            class_registry: None,
        }
    }

    /// Also keeps subscribers the scanned files instantiate or extend.
    pub fn with_registry(framework_bundle: bool, class_registry: Arc<Registry>) -> Self {
        EventSubscriberToAttribute {
            framework_bundle,
            class_registry: Some(class_registry),
        }
    }
}

/// A listener method, by its index among the class statements, and the attribute it gets.
struct Listener {
    statement: usize,
    attribute: String,
}

/// What a subscriber class gets.
struct Plan {
    interface_index: usize,
    subscribed_events: usize,
    listeners: Vec<Listener>,
}

impl Rule for EventSubscriberToAttribute {
    fn name(&self) -> &'static str {
        "event-subscriber-to-attribute"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if !self.framework_bundle {
            return false;
        }
        let arena = context.arena;
        let own_registry;
        let class_registry = match self.class_registry.as_deref() {
            Some(class_registry) => class_registry,
            None => {
                own_registry = file_registry(root);
                &own_registry
            }
        };
        let mut changed = false;
        each_class_mut(root, &mut |class, class_name| {
            if is_base_class(class)
                || class_name.is_empty()
                || class_registry.is_instantiated(class_name)
                || class_registry.extended_class_names().contains(class_name)
            {
                return;
            }
            let Some(plan) = plan(class) else {
                return;
            };
            let mut groups = Vec::new();
            for listener in &plan.listeners {
                let Some(group) = parse_attribute(arena, &listener.attribute) else {
                    return;
                };
                groups.push((listener.statement, group));
            }
            let Some(statements) = class.stmts.as_mut() else {
                return;
            };
            changed = true;
            for (index, group) in groups {
                if let Some(method) = statements.get_mut(index) {
                    append_groups(arena, method, vec![group]);
                }
            }
            remove_statements(arena, statements, &mut |statement| {
                node_address(statement) == plan.subscribed_events
            });
            remove_items(
                arena,
                &mut class.implements,
                &mut class.implements_separator_tkns,
                &mut None,
                &[plan.interface_index],
            );
            if class.implements.as_ref().is_none_or(|implements| implements.is_empty()) {
                class.implements = None;
                class.implements_separator_tkns = None;
                class.implements_tkn = None;
            }
        });
        changed
    }
}

fn plan(class: &StmtClass<'_>) -> Option<Plan> {
    let mut interface_index = None;
    for (index, name) in class.implements.iter().flatten().enumerate() {
        let resolved = resolved_name(name).unwrap_or_default();
        if resolved
            .strip_prefix('\\')
            .unwrap_or(resolved)
            .eq_ignore_ascii_case(EVENT_SUBSCRIBER_INTERFACE)
        {
            interface_index = Some(index);
        }
    }
    let interface_index = interface_index?;
    let statements = class.stmts.as_deref().unwrap_or_default();
    let subscribed_events = method_index(statements, "getSubscribedEvents")?;
    let Node::StmtClassMethod(method) = &statements[subscribed_events] else {
        return None;
    };
    let Some(Node::StmtStmtList(body)) = method.stmt.as_ref() else {
        return None;
    };
    let [Node::StmtReturn(return_statement)] = body.stmts.as_deref().unwrap_or_default() else {
        return None;
    };
    let items = array_items(return_statement.expr.as_ref()?)?;
    let listeners = resolve_listeners(class, &items)?;
    Some(Plan {
        interface_index,
        subscribed_events: node_address(&statements[subscribed_events]),
        listeners,
    })
}

/// The index of the method the class declares under the name, matched without regard to case.
fn method_index(statements: &[Node<'_>], name: &str) -> Option<usize> {
    statements.iter().position(|statement| {
        matches!(statement, Node::StmtClassMethod(method)
            if identifier_name(method.name.as_ref()).is_some_and(|own| own.eq_ignore_ascii_case(name)))
    })
}

fn resolve_listeners(class: &StmtClass<'_>, items: &[&ExprArrayItem<'_>]) -> Option<Vec<Listener>> {
    let statements = class.stmts.as_deref().unwrap_or_default();
    let mut listeners = Vec::new();
    for item in items {
        let key = item.key.as_ref()?;
        if item.ellipsis_tkn.is_some() || is_form_event(key) {
            return None;
        }
        let event = expression_source(key)?;
        for (method_name, priority) in methods_with_priorities(item.val.as_ref()?)? {
            let index = method_index(statements, &method_name)?;
            let Node::StmtClassMethod(method) = &statements[index] else {
                return None;
            };
            if has_attribute(method.attr_groups.as_deref().unwrap_or_default(), AS_EVENT_LISTENER) {
                return None;
            }
            let mut attribute = format!("\\{AS_EVENT_LISTENER}(event: {event}");
            if !priority.is_empty() {
                attribute.push_str(&format!(", priority: {priority}"));
            }
            attribute.push(')');
            listeners.push(Listener {
                statement: index,
                attribute,
            });
        }
    }
    (!listeners.is_empty()).then_some(listeners)
}

/// Reads `'method'`, `['method', priority]` or `[['method', priority], ['method2']]` into method and priority
/// source pairs, the default priority 0 dropped.
fn methods_with_priorities(value: &Node<'_>) -> Option<Vec<(String, String)>> {
    if let Some(name) = string_value(value) {
        return Some(vec![(String::from_utf8_lossy(&name).into_owned(), String::new())]);
    }
    let items = array_items(value)?;
    let first = items.first()?;
    let listener_arrays: Vec<&Node<'_>> = if matches!(first.val, Some(Node::ScalarString(_))) {
        vec![value]
    } else {
        items.iter().filter_map(|item| item.val.as_ref()).collect()
    };
    let mut methods = Vec::new();
    for listener_array in listener_arrays {
        let entries = array_items(listener_array)?;
        if entries.is_empty() || entries.len() > 2 || entries[0].key.is_some() {
            return None;
        }
        let name = string_value(entries[0].val.as_ref()?)?;
        let mut priority = String::new();
        if let Some(second) = entries.get(1) {
            if second.key.is_some() {
                return None;
            }
            let value = second.val.as_ref()?;
            if matches!(value, Node::ScalarString(_)) {
                return None;
            }
            priority = expression_source(value)?;
            if priority == "0" {
                priority = String::new();
            }
        }
        methods.push((String::from_utf8_lossy(&name).into_owned(), priority));
    }
    Some(methods)
}

/// Renders an event name or priority as attribute argument source: a literal, a negative number, or a class
/// constant fully qualified.
fn expression_source(node: &Node<'_>) -> Option<String> {
    match node {
        Node::ScalarString(_) | Node::ScalarLnumber(_) => Some(token_text(node)),
        Node::ExprUnaryMinus(minus) if matches!(minus.expr, Some(Node::ScalarLnumber(_))) => Some(token_text(node)),
        Node::ExprClassConstFetch(fetch) => {
            let constant = identifier_name(fetch.r#const.as_ref())?;
            let class_name = class_of(fetch)?;
            Some(format!("\\{class_name}::{constant}"))
        }
        _ => None,
    }
}

fn class_of(fetch: &ExprClassConstFetch<'_>) -> Option<String> {
    let class = fetch.class.as_ref()?;
    if !matches!(class, Node::Name(_) | Node::NameFullyQualified(_)) {
        return None;
    }
    let resolved = resolved_name(class)?;
    let class_name = resolved.strip_prefix('\\').unwrap_or(resolved);
    if ["self", "static", "parent"]
        .iter()
        .any(|keyword| class_name.eq_ignore_ascii_case(keyword))
    {
        return None;
    }
    Some(class_name.to_string())
}

/// Whether the key is a FormEvents constant, a form event class or a `form.*` event name.
fn is_form_event(key: &Node<'_>) -> bool {
    if let Node::ExprClassConstFetch(fetch) = key {
        return class_of(fetch).is_none_or(|class_name| {
            class_name.eq_ignore_ascii_case(FORM_EVENTS) || class_name.starts_with(FORM_EVENT_PREFIX)
        });
    }
    string_value(key).is_some_and(|name| name.starts_with(b"form."))
}

/// Whether the class is meant to be extended: abstract, or not final and carrying a protected property or method.
fn is_base_class(class: &StmtClass<'_>) -> bool {
    let modifiers = class.modifiers.as_deref();
    if has_modifier(modifiers, "abstract") {
        return true;
    }
    if has_modifier(modifiers, "final") {
        return false;
    }
    class.stmts.iter().flatten().any(|statement| match statement {
        Node::StmtPropertyList(member) => has_modifier(member.modifiers.as_deref(), "protected"),
        Node::StmtClassMethod(member) => has_modifier(member.modifiers.as_deref(), "protected"),
        _ => false,
    })
}

#[cfg(test)]
mod tests {
    use super::EventSubscriberToAttribute;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&EventSubscriberToAttribute::new(true), source, expected);
    }

    #[test]
    fn drop_default_priority() {
        check(
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\Class_\EventSubscriberToAttributeRector\Fixture;

class DropDefaultPriorityEventSubscriber implements \Symfony\Component\EventDispatcher\EventSubscriberInterface
{
    public function callMe()
    {
    }
    /**
     * @return array<string, mixed>
     */
    public static function getSubscribedEvents(): array
    {
        return ['some_event' => ['callMe', 0]];
    }
}"#,
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\Class_\EventSubscriberToAttributeRector\Fixture;

class DropDefaultPriorityEventSubscriber
{
    #[\Symfony\Component\EventDispatcher\Attribute\AsEventListener(event: 'some_event')]
    public function callMe()
    {
    }
}"#,
        );
    }

    #[test]
    fn multiple_event_subscriptions() {
        check(
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\Class_\EventSubscriberToAttributeRector\Fixture;

class MultipleEventSubscriptions implements \Symfony\Component\EventDispatcher\EventSubscriberInterface
{
    public function callMe()
    {
    }

    public function singles()
    {
    }

    public function meToo()
    {
    }
    /**
     * @return array<string, mixed>
     */
    public static function getSubscribedEvents(): array
    {
        return ['single_event' => 'singles', 'multi_event' => [['callMe'], ['meToo']]];
    }
}"#,
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\Class_\EventSubscriberToAttributeRector\Fixture;

class MultipleEventSubscriptions
{
    #[\Symfony\Component\EventDispatcher\Attribute\AsEventListener(event: 'multi_event')]
    public function callMe()
    {
    }

    #[\Symfony\Component\EventDispatcher\Attribute\AsEventListener(event: 'single_event')]
    public function singles()
    {
    }

    #[\Symfony\Component\EventDispatcher\Attribute\AsEventListener(event: 'multi_event')]
    public function meToo()
    {
    }
}"#,
        );
    }

    #[test]
    fn multiple_mixed_methods() {
        check(
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\Class_\EventSubscriberToAttributeRector\Fixture;

use Symfony\Component\HttpKernel\Event\ExceptionEvent;

class MultipleMixedMethods implements \Symfony\Component\EventDispatcher\EventSubscriberInterface
{
    public function onKernelException(ExceptionEvent $event)
    {
    }

    public function singles()
    {
    }

    public function unknownMethod()
    {
    }
    /**
     * @return array<string, mixed>
     */
    public static function getSubscribedEvents(): array
    {
        return ['single_event' => 'singles', \Symfony\Component\HttpKernel\KernelEvents::EXCEPTION => 'onKernelException'];
    }
}"#,
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\Class_\EventSubscriberToAttributeRector\Fixture;

use Symfony\Component\HttpKernel\Event\ExceptionEvent;

class MultipleMixedMethods
{
    #[\Symfony\Component\EventDispatcher\Attribute\AsEventListener(event: \Symfony\Component\HttpKernel\KernelEvents::EXCEPTION)]
    public function onKernelException(ExceptionEvent $event)
    {
    }

    #[\Symfony\Component\EventDispatcher\Attribute\AsEventListener(event: 'single_event')]
    public function singles()
    {
    }

    public function unknownMethod()
    {
    }
}"#,
        );
    }

    #[test]
    fn with_priority_listener() {
        check(
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\Class_\EventSubscriberToAttributeRector\Fixture;

class WithPriorityEventSubscriber implements \Symfony\Component\EventDispatcher\EventSubscriberInterface
{
    public function callMe()
    {
    }
    /**
     * @return array<string, mixed>
     */
    public static function getSubscribedEvents(): array
    {
        return ['some_event' => ['callMe', 1540]];
    }
}"#,
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\Class_\EventSubscriberToAttributeRector\Fixture;

class WithPriorityEventSubscriber
{
    #[\Symfony\Component\EventDispatcher\Attribute\AsEventListener(event: 'some_event', priority: 1540)]
    public function callMe()
    {
    }
}"#,
        );
    }

    #[test]
    fn skip_form_events() {
        let source = r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\Class_\EventSubscriberToAttributeRector\Fixture;

use Symfony\Component\EventDispatcher\EventSubscriberInterface;
use Symfony\Component\Form\FormEvents;

class SkipFormEvents implements EventSubscriberInterface
{
    public static function getSubscribedEvents(): array
    {
        return [
            FormEvents::PRE_SUBMIT => 'preSubmitData',
        ];
    }

    public function preSubmitData()
    {
    }
}"#;
        check(source, source);
    }

    #[test]
    fn skip_string_priority() {
        let source = r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\Class_\EventSubscriberToAttributeRector\Fixture;

class SkipStringPriority implements \Symfony\Component\EventDispatcher\EventSubscriberInterface
{
    public function callMe()
    {
    }

    public static function getSubscribedEvents(): array
    {
        return ['some_event' => ['callMe', 'high']];
    }
}"#;
        check(source, source);
    }

    #[test]
    fn skip_missing_method() {
        let source = r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\Class_\EventSubscriberToAttributeRector\Fixture;

class SkipMissingMethod implements \Symfony\Component\EventDispatcher\EventSubscriberInterface
{
    public function callMe()
    {
    }

    public static function getSubscribedEvents(): array
    {
        return ['first_event' => 'callMe', 'second_event' => 'doesNotExist'];
    }
}"#;
        check(source, source);
    }

    #[test]
    fn skip_instantiated() {
        let source = r#"<?php

class ManualSubscriber implements \Symfony\Component\EventDispatcher\EventSubscriberInterface
{
    public function callMe()
    {
    }

    public static function getSubscribedEvents(): array
    {
        return ['some_event' => 'callMe'];
    }
}

$dispatcher->addSubscriber(new ManualSubscriber());"#;
        check(source, source);
    }

    #[test]
    fn skip_base_class_with_protected_member() {
        let source = r#"<?php

class BaseSubscriber implements \Symfony\Component\EventDispatcher\EventSubscriberInterface
{
    protected array $types = [];

    public function callMe()
    {
    }

    public static function getSubscribedEvents(): array
    {
        return ['some_event' => 'callMe'];
    }
}"#;
        check(source, source);
    }

    #[test]
    fn apply_without_framework_bundle() {
        let source = r#"<?php

class SomeSubscriber implements \Symfony\Component\EventDispatcher\EventSubscriberInterface
{
    public function callMe()
    {
    }

    public static function getSubscribedEvents(): array
    {
        return ['some_event' => 'callMe'];
    }
}"#;
        assert_rule(&EventSubscriberToAttribute::new(false), source, source);
    }
}
