//! Turns a Doctrine event subscriber into a listener registered with
//! `#[AsDoctrineListener]` attributes, as DoctrineBundle 2.10 deprecated
//! subscribers. Beyond Rector it only acts when getSubscribedEvents() is a
//! single return of a list of events, so no event it computes is lost.

use php_parser::ast::{Node, StmtClass, StmtClassMethod, Vec};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrineannotation::{append_groups, parse_attribute};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect_mut, remove_statements, set_leading_trivia};
use rustor_base::rule::internal::snippet;
use rustor_base::rule::internal::tokens;

const LISTENER_ATTRIBUTE: &str = "Doctrine\\Bundle\\DoctrineBundle\\Attribute\\AsDoctrineListener";

const SUBSCRIBER_INTERFACES: [&str; 2] = [
    "Doctrine\\Common\\EventSubscriber",
    "Doctrine\\Bundle\\DoctrineBundle\\EventSubscriber\\EventSubscriberInterface",
];

/// Replaces the subscriber interface and its getSubscribedEvents() with one
/// `#[\Doctrine\Bundle\DoctrineBundle\Attribute\AsDoctrineListener(event: ...)]`
/// per subscribed event. Requires PHP 8.0+.
pub struct EventSubscriberInterfaceToAttribute {
    php_version: Option<Version>,
}

impl EventSubscriberInterfaceToAttribute {
    pub fn new(php_version: Option<Version>) -> Self {
        EventSubscriberInterfaceToAttribute { php_version }
    }
}

impl Rule for EventSubscriberInterfaceToAttribute {
    fn name(&self) -> &'static str {
        "doctrine-event-subscriber-interface-to-attribute"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self.php_version.is_some_and(|version| version < Version::new(8, 0)) {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = &*node else {
                return true;
            };
            if !class.implements.iter().flatten().any(is_subscriber_interface) {
                return true;
            }
            let Some((method_address, events)) = subscribed_events(class) else {
                return true;
            };
            let mut groups = std::vec::Vec::new();
            for event in events {
                let Some(group) = parse_attribute(arena, &format!("\\{LISTENER_ATTRIBUTE}(event: {event})")) else {
                    return true;
                };
                groups.push(group);
            }
            changed = true;
            if let Node::StmtClass(class) = &mut *node {
                remove_subscriber_interfaces(arena, class);
                if let Some(statements) = class.stmts.as_mut() {
                    remove_statements(
                        arena,
                        statements,
                        &mut |statement| matches!(statement, Node::StmtClassMethod(method) if method_address_of(method) == method_address),
                    );
                }
            }
            append_groups(arena, node, groups);
            true
        });
        changed
    }
}

fn method_address_of(method: &StmtClassMethod<'_>) -> usize {
    std::ptr::from_ref(method) as usize
}

fn is_subscriber_interface(name: &Node<'_>) -> bool {
    let resolved = resolved_name(name).unwrap_or_default();
    let resolved = resolved.strip_prefix('\\').unwrap_or(resolved);
    SUBSCRIBER_INTERFACES
        .iter()
        .any(|subscriber| resolved.eq_ignore_ascii_case(subscriber))
}

/// The method getSubscribedEvents() and the events it returns, printed: its
/// body must be a single return of an array listing them without keys.
fn subscribed_events(class: &StmtClass<'_>) -> Option<(usize, std::vec::Vec<String>)> {
    for statement in class.stmts.iter().flatten() {
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        if !identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("getSubscribedEvents")) {
            continue;
        }
        let Some(Node::StmtStmtList(body)) = method.stmt.as_ref() else {
            return None;
        };
        let [Node::StmtReturn(returned)] = body.stmts.as_deref().unwrap_or_default() else {
            return None;
        };
        let Some(Node::ExprArray(array)) = returned.expr.as_ref() else {
            return None;
        };
        let mut events = std::vec::Vec::new();
        for item in array.items.iter().flatten() {
            let Node::ExprArrayItem(item) = item else {
                return None;
            };
            let Some(value) = item.val.as_ref() else {
                continue;
            };
            if item.key.is_some() || item.ampersand_tkn.is_some() || item.ellipsis_tkn.is_some() {
                return None;
            }
            events.push(snippet::print(value));
        }
        return (!events.is_empty()).then(|| (method_address_of(method), events));
    }
    None
}

/// Drops the subscriber interfaces from the implements list, and the
/// `implements` keyword with the last of them.
fn remove_subscriber_interfaces<'a>(arena: &'a php_parser::ast::Arena, class: &mut StmtClass<'a>) {
    let mut kept = Vec::new_in(arena);
    for name in class.implements.take().into_iter().flatten() {
        if !is_subscriber_interface(&name) {
            kept.push(name);
        }
    }
    if kept.is_empty() {
        class.implements_tkn = None;
        class.implements_separator_tkns = None;
        return;
    }
    set_leading_trivia(arena, &mut kept[0], tokens::whitespace(arena, " "));
    let kept_count = kept.len();
    class.implements = Some(kept);
    if let Some(separators) = class.implements_separator_tkns.as_mut() {
        separators.truncate(kept_count - 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&EventSubscriberInterfaceToAttribute::new(None), source, expected);
    }

    #[test]
    fn replaces_the_subscriber_interface_with_listener_attributes() {
        check(
            r#"<?php
use Doctrine\Common\EventSubscriber;
use Doctrine\ORM\Events;

class MyEventSubscriber implements EventSubscriber
{
    public function getSubscribedEvents()
    {
        return array(
            Events::postUpdate,
            'postPersist',
        );
    }

    public function postUpdate($args)
    {
    }
}"#,
            r#"<?php
use Doctrine\Common\EventSubscriber;
use Doctrine\ORM\Events;

#[\Doctrine\Bundle\DoctrineBundle\Attribute\AsDoctrineListener(event: Events::postUpdate)]
#[\Doctrine\Bundle\DoctrineBundle\Attribute\AsDoctrineListener(event: 'postPersist')]
class MyEventSubscriber
{
    public function postUpdate($args)
    {
    }
}"#,
        );
    }

    #[test]
    fn keeps_the_other_implemented_interfaces() {
        check(
            r#"<?php
use Doctrine\ORM\Events;

final class MyEventSubscriber implements \Doctrine\Bundle\DoctrineBundle\EventSubscriber\EventSubscriberInterface, \Countable
{
    public function getSubscribedEvents()
    {
        return [Events::prePersist];
    }

    public function count(): int
    {
        return 0;
    }
}"#,
            r#"<?php
use Doctrine\ORM\Events;

#[\Doctrine\Bundle\DoctrineBundle\Attribute\AsDoctrineListener(event: Events::prePersist)]
final class MyEventSubscriber implements \Countable
{
    public function count(): int
    {
        return 0;
    }
}"#,
        );
    }

    #[test]
    fn leaves_computed_events_untouched() {
        check(
            r#"<?php
use Doctrine\Common\EventSubscriber;

class MyEventSubscriber implements EventSubscriber
{
    public function getSubscribedEvents()
    {
        $events = ['postPersist'];
        return $events;
    }
}"#,
            r#"<?php
use Doctrine\Common\EventSubscriber;

class MyEventSubscriber implements EventSubscriber
{
    public function getSubscribedEvents()
    {
        $events = ['postPersist'];
        return $events;
    }
}"#,
        );
    }
}
