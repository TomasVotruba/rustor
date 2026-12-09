//! Puts the event object first in EventDispatcher::dispatch() - port of Rector's
//! MakeDispatchFirstArgumentEventRector.
//!
//! Rector swaps whenever PHPStan types the first argument a string. Here that is a string literal, a concatenation
//! or a `::class` fetch; a constant such as `KernelEvents::REQUEST` is declined, its value unseen.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Arena, ExprClassConstFetch, ExprMethodCall, Node};
use php_parser::visitor::leading::leading_token;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect_mut, set_leading_trivia, token_text};
use rustor_base::rule::internal::objecttype::{self, Resolver, Scope};
use rustor_base::rule::internal::symfony::{is_event_dispatcher, plain_arguments};

/// What to do with a dispatch() call.
#[derive(Clone, Copy)]
struct Change {
    swap: bool,
    remove_second: bool,
}

/// Turns `dispatch('name', $event)` into `dispatch($event, 'name')`, and drops an event name that only repeats the
/// event class.
#[derive(Default)]
pub struct MakeDispatchFirstArgumentEvent {
    class_registry: Option<Arc<Registry>>,
}

impl MakeDispatchFirstArgumentEvent {
    /// Proves dispatcher implementations declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        MakeDispatchFirstArgumentEvent {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for MakeDispatchFirstArgumentEvent {
    fn name(&self) -> &'static str {
        "symfony-make-dispatch-first-argument-event"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changes: HashMap<usize, Change> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                if let Some(change) = change(&resolver, call, scope) {
                    changes.insert(node_address(node), change);
                }
            });
        }
        if changes.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            let Some(change) = changes.get(&node_address(node)).copied() else {
                return true;
            };
            if let Node::ExprMethodCall(call) = node {
                if change.swap {
                    swap_arguments(arena, call);
                }
                if change.remove_second {
                    remove_second_argument(call);
                }
            }
            true
        });
        true
    }
}

fn change<'t, 'a>(resolver: &Resolver<'t, 'a, '_>, call: &ExprMethodCall<'a>, scope: &Scope<'t, 'a>) -> Option<Change> {
    let arguments = call.args.as_deref().unwrap_or_default();
    if arguments.len() != 2 || !plain_arguments(arguments) {
        return None;
    }
    if !identifier_name(call.method.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("dispatch")) {
        return None;
    }
    if !is_event_dispatcher(resolver, call.var.as_ref()?, scope) {
        return None;
    }
    let (Node::Argument(first), Node::Argument(second)) = (&arguments[0], &arguments[1]) else {
        return None;
    };
    let (first, second) = (first.expr.as_ref()?, second.expr.as_ref()?);
    if is_string(first) {
        return Some(Change {
            swap: true,
            remove_second: is_event_class_name(resolver, first, second, scope),
        });
    }
    let get_class = funccall::named(second, "get_class", 1)?;
    let Some(Node::Argument(class_argument)) = get_class.args.as_deref().unwrap_or_default().first() else {
        return None;
    };
    let class_expr = class_argument.expr.as_ref()?;
    (token_text(class_expr) == token_text(first)).then_some(Change {
        swap: false,
        remove_second: true,
    })
}

fn is_string(expr: &Node<'_>) -> bool {
    match expr {
        Node::ScalarString(_) | Node::ScalarEncapsed(_) | Node::ScalarHeredoc(_) | Node::ExprBinaryConcat(_) => true,
        Node::ExprClassConstFetch(fetch) => is_class_fetch(fetch),
        _ => false,
    }
}

fn is_class_fetch(fetch: &ExprClassConstFetch<'_>) -> bool {
    identifier_name(fetch.r#const.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("class"))
}

/// Whether name is `X::class` naming the one class the event is.
fn is_event_class_name<'t, 'a>(
    resolver: &Resolver<'t, 'a, '_>,
    name: &Node<'_>,
    event: &Node<'_>,
    scope: &Scope<'t, 'a>,
) -> bool {
    let Node::ExprClassConstFetch(fetch) = name else {
        return false;
    };
    if !is_class_fetch(fetch) {
        return false;
    }
    let Some(class_name) = fetch.class.as_ref().and_then(resolved_name) else {
        return false;
    };
    let class_name = class_name.strip_prefix('\\').unwrap_or(class_name);
    resolver
        .object_types(event, scope)
        .is_some_and(|types| types.len() == 1 && class_name.eq_ignore_ascii_case(&types[0]))
}

/// Swaps the two arguments, each position keeping its leading whitespace.
fn swap_arguments<'a>(arena: &'a Arena, call: &mut ExprMethodCall<'a>) {
    let Some(arguments) = call.args.as_mut() else {
        return;
    };
    if arguments.len() < 2 {
        return;
    }
    let first_trivia = leading_token(&arguments[0]).map(|token| token.free_floating);
    let second_trivia = leading_token(&arguments[1]).map(|token| token.free_floating);
    if let (Some(first_trivia), Some(second_trivia)) = (first_trivia, second_trivia) {
        set_leading_trivia(arena, &mut arguments[0], second_trivia);
        set_leading_trivia(arena, &mut arguments[1], first_trivia);
    }
    arguments.swap(0, 1);
}

fn remove_second_argument(call: &mut ExprMethodCall<'_>) {
    if let Some(arguments) = call.args.as_mut() {
        arguments.truncate(1);
    }
    if let Some(separators) = call.separator_tkns.as_mut()
        && !separators.is_empty()
    {
        separators.remove(0);
    }
}

#[cfg(test)]
mod tests {
    use super::MakeDispatchFirstArgumentEvent;
    use rustor_base::testing::assert_rule;

    #[test]
    fn puts_the_event_first() {
        assert_rule(
            &MakeDispatchFirstArgumentEvent::default(),
            r#"<?php
use Symfony\Contracts\EventDispatcher\EventDispatcherInterface;
class SomeClass
{
    public function run(EventDispatcherInterface $eventDispatcher)
    {
        $eventDispatcher->dispatch('event_name', new Event());
        $eventDispatcher->dispatch(new Event(), 'event_name');
    }
}"#,
            r#"<?php
use Symfony\Contracts\EventDispatcher\EventDispatcherInterface;
class SomeClass
{
    public function run(EventDispatcherInterface $eventDispatcher)
    {
        $eventDispatcher->dispatch(new Event(), 'event_name');
        $eventDispatcher->dispatch(new Event(), 'event_name');
    }
}"#,
        );
    }

    #[test]
    fn drops_a_name_repeating_the_event_class() {
        assert_rule(
            &MakeDispatchFirstArgumentEvent::default(),
            r#"<?php
use Symfony\Component\EventDispatcher\EventDispatcher;
class EventClassConstant
{
    public function run(EventDispatcher $eventDispatcher)
    {
        $customEvent = new CustomEvent();
        $eventDispatcher->dispatch(CustomEvent::class, $customEvent);
        $eventDispatcher->dispatch($customEvent, get_class($customEvent));
    }
}"#,
            r#"<?php
use Symfony\Component\EventDispatcher\EventDispatcher;
class EventClassConstant
{
    public function run(EventDispatcher $eventDispatcher)
    {
        $customEvent = new CustomEvent();
        $eventDispatcher->dispatch($customEvent);
        $eventDispatcher->dispatch($customEvent);
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_constant_name_and_an_unknown_dispatcher_untouched() {
        assert_rule(
            &MakeDispatchFirstArgumentEvent::default(),
            r#"<?php
use Symfony\Component\EventDispatcher\EventDispatcher;
class SkipConstant
{
    public function run(EventDispatcher $eventDispatcher, $other)
    {
        $eventDispatcher->dispatch(KernelEvents::REQUEST, $event);
        $other->dispatch('event_name', new Event());
    }
}"#,
            r#"<?php
use Symfony\Component\EventDispatcher\EventDispatcher;
class SkipConstant
{
    public function run(EventDispatcher $eventDispatcher, $other)
    {
        $eventDispatcher->dispatch(KernelEvents::REQUEST, $event);
        $other->dispatch('event_name', new Event());
    }
}"#,
        );
    }
}
