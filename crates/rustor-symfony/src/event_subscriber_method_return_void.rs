//! Makes an event subscriber's hook method return void when it only returns the event.
//!
//! `return $event->setResult();` becomes `$event->setResult();`, followed by a bare `return;` unless it is the last
//! statement of the method.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Arena, IntoNode, Node, StmtClassMethod, StmtExpression, StmtReturn, Vec as ArenaVec};
use php_parser::token::TokenId;

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::string_value;
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::localcallee;
use rustor_base::rule::internal::methodreturn::{collect_returns, contains_yield, type_identifier};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{
    indentation, inspect, inspect_mut, rewrite_statements, set_leading_trivia,
};
use rustor_base::rule::internal::scope;
use rustor_base::rule::internal::symfony::{
    EVENT_SUBSCRIBER_INTERFACE, array_items, is_instance_of_through_calls, is_subtype,
};
use rustor_base::rule::internal::tokens;

const EVENT_CLASSES: &[&str] = &[
    "Symfony\\Contracts\\EventDispatcher\\Event",
    "Symfony\\Component\\EventDispatcher\\Event",
];

/// Rewrites the hook methods.
#[derive(Default)]
pub struct EventSubscriberMethodReturnVoid {
    class_registry: Option<Arc<Registry>>,
    collector: Option<Arc<Collector>>,
}

impl EventSubscriberMethodReturnVoid {
    pub fn new() -> Self {
        Self::default()
    }

    /// Proves the event classes and the method return types among every scanned file.
    pub fn with_registry(class_registry: Arc<Registry>, collector: Arc<Collector>) -> Self {
        EventSubscriberMethodReturnVoid {
            class_registry: Some(class_registry),
            collector: Some(collector),
        }
    }
}

/// The returns of a hook method to rewrite, by address, and the address of its last statement.
struct Plan {
    returns: HashSet<usize>,
    last: Option<usize>,
}

impl Rule for EventSubscriberMethodReturnVoid {
    fn name(&self) -> &'static str {
        "event-subscriber-method-return-void"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["getsubscribedevents"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut plans: HashMap<usize, Plan> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let own_collector;
            let collector = match self.collector.as_deref() {
                Some(collector) => collector,
                None => {
                    let mut collector = Collector::new();
                    collector.collect(tree);
                    own_collector = collector;
                    &own_collector
                }
            };
            let resolver = context.object_types(tree, self.class_registry.as_deref());
            scope::walk(tree, &mut |node, scope| {
                let Node::StmtClass(class) = node else {
                    return;
                };
                if !is_subtype(&resolver, &scope.class_name, EVENT_SUBSCRIBER_INTERFACE) {
                    return;
                }
                let Some(subscribed_events) = localcallee::method(class, "getSubscribedEvents") else {
                    return;
                };
                let Some(body) = subscribed_events.stmt.as_ref() else {
                    return;
                };
                let mut seen = HashSet::new();
                for hook_name in hook_method_names(body) {
                    if !seen.insert(hook_name.to_lowercase()) {
                        continue;
                    }
                    let Some(method_node) = class_method_node(class.stmts.as_deref().unwrap_or_default(), &hook_name)
                    else {
                        continue;
                    };
                    let Node::StmtClassMethod(method) = method_node else {
                        continue;
                    };
                    let mut method_scope = scope.clone();
                    method_scope.function = Some(method_node);
                    let is_event = |expr: &Node<'_>| {
                        is_instance_of_through_calls(&resolver, Some(collector), expr, &method_scope, EVENT_CLASSES)
                    };
                    if let Some(plan) = plan(method, &is_event) {
                        plans.insert(node_address(method_node), plan);
                    }
                }
            });
        }
        if plans.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            if let Some(plan) = plans.remove(&node_address(node))
                && let Node::StmtClassMethod(method) = node
            {
                refactor_hook(arena, method, &plan);
            }
            true
        });
        true
    }
}

fn class_method_node<'t, 'a>(statements: &'t [Node<'a>], name: &str) -> Option<&'t Node<'a>> {
    statements.iter().find(|statement| {
        matches!(statement, Node::StmtClassMethod(method)
            if identifier_name(method.name.as_ref()).is_some_and(|own| own.eq_ignore_ascii_case(name)))
    })
}

fn plan(method: &StmtClassMethod<'_>, is_event: &dyn Fn(&Node<'_>) -> bool) -> Option<Plan> {
    if matches!(method.return_type, Some(Node::Identifier(_)))
        && identifier_name(method.return_type.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("void"))
    {
        return None;
    }
    let body @ Node::StmtStmtList(list) = method.stmt.as_ref()? else {
        return None;
    };
    if contains_yield(body) {
        return None;
    }
    let mut returns = HashSet::new();
    for return_statement in collect_returns(body) {
        let Some(expr) = return_statement.expr.as_ref() else {
            continue;
        };
        if !is_event(expr) {
            return None;
        }
        returns.insert(std::ptr::from_ref(&return_statement.attributes) as usize);
    }
    if returns.is_empty() {
        return None;
    }
    let last = list.stmts.as_deref().and_then(<[Node<'_>]>::last).map(node_address);
    Some(Plan { returns, last })
}

fn refactor_hook<'a>(arena: &'a Arena, method: &mut StmtClassMethod<'a>, plan: &Plan) {
    let Some(body) = method.stmt.as_mut() else {
        return;
    };
    rewrite_statements(body, &mut |statements| {
        if !statements.iter().any(|statement| is_planned(statement, plan)) {
            return;
        }
        let mut rewritten = ArenaVec::with_capacity_in(statements.len() + 1, arena);
        for statement in statements.drain(..) {
            if !is_planned(&statement, plan) {
                rewritten.push(statement);
                continue;
            }
            let address = node_address(&statement);
            let indent = indentation(&statement);
            let Node::StmtReturn(return_statement) = statement else {
                continue;
            };
            rewritten.push(expression_of(arena, return_statement));
            if plan.last != Some(address) {
                rewritten.push(bare_return(arena, &indent));
            }
        }
        *statements = rewritten;
    });
    method.return_type = Some(type_identifier(arena, "void"));
}

fn is_planned(statement: &Node<'_>, plan: &Plan) -> bool {
    matches!(statement, Node::StmtReturn(_)) && plan.returns.contains(&node_address(statement))
}

/// Turns `return <expr>;` into `<expr>;`, keeping its leading comments and line.
fn expression_of<'a>(arena: &'a Arena, return_statement: &'a mut StmtReturn<'a>) -> Node<'a> {
    let mut expr = return_statement.expr.take();
    if let Some(expr) = expr.as_mut() {
        set_leading_trivia(
            arena,
            expr,
            return_statement.return_tkn.and_then(|token| token.free_floating),
        );
    }
    StmtExpression {
        expr,
        semi_colon_tkn: return_statement.semi_colon_tkn,
        ..Default::default()
    }
    .node(arena)
}

fn bare_return<'a>(arena: &'a Arena, indent: &str) -> Node<'a> {
    StmtReturn {
        return_tkn: Some(tokens::with_trivia(
            arena,
            tokens::token(arena, TokenId::T_RETURN, "return"),
            tokens::whitespace(arena, &format!("\n{indent}")),
        )),
        semi_colon_tkn: Some(tokens::char_token(arena, b';')),
        ..Default::default()
    }
    .node(arena)
}

/// Reads the listener method names from the arrays getSubscribedEvents() returns: `'method'`, `['method', priority]`
/// or `[['method', priority], ['method2']]`.
fn hook_method_names(body: &Node<'_>) -> Vec<String> {
    let mut names = Vec::new();
    inspect(body, &mut |node| {
        if let Node::StmtReturn(return_statement) = node
            && let Some(items) = return_statement.expr.as_ref().and_then(array_items)
        {
            for item in items {
                if let Some(value) = item.val.as_ref() {
                    names.extend(listener_names(value));
                }
            }
        }
        true
    });
    names
}

fn listener_names(value: &Node<'_>) -> Vec<String> {
    if let Some(name) = string_value(value) {
        return vec![String::from_utf8_lossy(&name).into_owned()];
    }
    let Some(items) = array_items(value) else {
        return Vec::new();
    };
    let Some(first) = items.first() else {
        return Vec::new();
    };
    if let Some(name) = first.val.as_ref().and_then(string_value) {
        return vec![String::from_utf8_lossy(&name).into_owned()];
    }
    let mut names = Vec::new();
    for item in items {
        let Some(nested) = item.val.as_ref().and_then(array_items) else {
            continue;
        };
        if let Some(name) = nested
            .first()
            .and_then(|first| first.val.as_ref())
            .and_then(string_value)
        {
            names.push(String::from_utf8_lossy(&name).into_owned());
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::EventSubscriberMethodReturnVoid;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&EventSubscriberMethodReturnVoid::new(), source, expected);
    }

    #[test]
    fn early_return_in_condition() {
        check(
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\Class_\EventSubscriberMethodReturnVoidRector\Fixture;

use Symfony\Component\EventDispatcher\EventSubscriberInterface;

final class SomeEvent extends \Symfony\Contracts\EventDispatcher\Event
{
    public function setResult(string $result): self
    {
        return $this;
    }

    public function setFailed(string $message): self
    {
        return $this;
    }
}

final class EarlyReturnInCondition implements EventSubscriberInterface
{
    public function onEvent(SomeEvent $event): SomeEvent
    {
        if (mt_rand(0, 1)) {
            return $event->setResult('yes');
        }

        return $event->setFailed('no');
    }

    public static function getSubscribedEvents(): array
    {
        return ['some_event' => 'onEvent'];
    }
}"#,
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\Class_\EventSubscriberMethodReturnVoidRector\Fixture;

use Symfony\Component\EventDispatcher\EventSubscriberInterface;

final class SomeEvent extends \Symfony\Contracts\EventDispatcher\Event
{
    public function setResult(string $result): self
    {
        return $this;
    }

    public function setFailed(string $message): self
    {
        return $this;
    }
}

final class EarlyReturnInCondition implements EventSubscriberInterface
{
    public function onEvent(SomeEvent $event): void
    {
        if (mt_rand(0, 1)) {
            $event->setResult('yes');
            return;
        }

        $event->setFailed('no');
    }

    public static function getSubscribedEvents(): array
    {
        return ['some_event' => 'onEvent'];
    }
}"#,
        );
    }

    #[test]
    fn listener_with_priority() {
        check(
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\Class_\EventSubscriberMethodReturnVoidRector\Fixture;

use Symfony\Component\EventDispatcher\EventSubscriberInterface;

final class SomeEvent extends \Symfony\Contracts\EventDispatcher\Event
{
    public function setResult(string $result): self
    {
        return $this;
    }

    public function setFailed(string $message): self
    {
        return $this;
    }
}

final class ListenerWithPriority implements EventSubscriberInterface
{
    public static function getSubscribedEvents(): array
    {
        return [
            'first_event' => ['onFirst', 10],
            'second_event' => [['onSecond', 5], ['onSecondToo']],
        ];
    }

    public function onFirst(SomeEvent $event): SomeEvent
    {
        return $event->setResult('first');
    }

    public function onSecond(SomeEvent $event): SomeEvent
    {
        return $event->setResult('second');
    }

    public function onSecondToo(SomeEvent $event): SomeEvent
    {
        return $event->setResult('second too');
    }
}"#,
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\Class_\EventSubscriberMethodReturnVoidRector\Fixture;

use Symfony\Component\EventDispatcher\EventSubscriberInterface;

final class SomeEvent extends \Symfony\Contracts\EventDispatcher\Event
{
    public function setResult(string $result): self
    {
        return $this;
    }

    public function setFailed(string $message): self
    {
        return $this;
    }
}

final class ListenerWithPriority implements EventSubscriberInterface
{
    public static function getSubscribedEvents(): array
    {
        return [
            'first_event' => ['onFirst', 10],
            'second_event' => [['onSecond', 5], ['onSecondToo']],
        ];
    }

    public function onFirst(SomeEvent $event): void
    {
        $event->setResult('first');
    }

    public function onSecond(SomeEvent $event): void
    {
        $event->setResult('second');
    }

    public function onSecondToo(SomeEvent $event): void
    {
        $event->setResult('second too');
    }
}"#,
        );
    }

    #[test]
    fn skip_method_not_registered() {
        let source = r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\Class_\EventSubscriberMethodReturnVoidRector\Fixture;

use Symfony\Component\EventDispatcher\EventSubscriberInterface;

final class SomeEvent extends \Symfony\Contracts\EventDispatcher\Event
{
    public function setResult(string $result): self
    {
        return $this;
    }

    public function setFailed(string $message): self
    {
        return $this;
    }
}

final class SkipMethodNotRegistered implements EventSubscriberInterface
{
    public static function getSubscribedEvents(): array
    {
        return ['some_event' => 'onEvent'];
    }

    public function onEvent(SomeEvent $event): void
    {
        $event->setResult('value');
    }

    public function notAHook(SomeEvent $event): SomeEvent
    {
        return $event->setResult('value');
    }
}"#;
        check(source, source);
    }

    #[test]
    fn skip_non_event_return() {
        let source = r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\Class_\EventSubscriberMethodReturnVoidRector\Fixture;

use Symfony\Component\EventDispatcher\EventSubscriberInterface;

final class SomeEvent extends \Symfony\Contracts\EventDispatcher\Event
{
    public function setResult(string $result): self
    {
        return $this;
    }

    public function setFailed(string $message): self
    {
        return $this;
    }
}

final class SkipNonEventReturn implements EventSubscriberInterface
{
    public function onEvent(SomeEvent $event): bool
    {
        return $event->isPropagationStopped();
    }

    public static function getSubscribedEvents(): array
    {
        return ['some_event' => 'onEvent'];
    }
}"#;
        check(source, source);
    }

    #[test]
    fn skip_not_subscriber() {
        let source = r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\Class_\EventSubscriberMethodReturnVoidRector\Fixture;


final class SomeEvent extends \Symfony\Contracts\EventDispatcher\Event
{
    public function setResult(string $result): self
    {
        return $this;
    }

    public function setFailed(string $message): self
    {
        return $this;
    }
}

final class SkipNotSubscriber
{
    public function onEvent(SomeEvent $event): SomeEvent
    {
        return $event->setResult('value');
    }
}"#;
        check(source, source);
    }
}
