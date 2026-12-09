//! Replaces Schedule::with(), deprecated in Symfony 8.2, with add() on a fresh Schedule.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token};
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::sideeffect;
use rustor_base::rule::internal::snippet::parse_expression;
use rustor_base::rule::internal::symfony::{rename, set_leading};

const SCHEDULE_CLASS: &str = "Symfony\\Component\\Scheduler\\Schedule";

/// Turns `$schedule->with($message)` into `(new \Symfony\Component\Scheduler\Schedule())->add($message)`: with()
/// always derives from a fresh, empty Schedule. The receiver is dropped, so only one whose evaluation has no effect
/// changes.
#[derive(Default)]
pub struct ScheduleWithToAdd {
    class_registry: Option<Arc<Registry>>,
}

impl ScheduleWithToAdd {
    /// Also matches Schedule subclasses declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        ScheduleWithToAdd {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for ScheduleWithToAdd {
    fn name(&self) -> &'static str {
        "schedule-with-to-add"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut calls: HashSet<usize> = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                if !identifier_name(call.method.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("with")) {
                    return;
                }
                let Some(var) = call.var.as_ref() else {
                    return;
                };
                let is_schedule = resolver
                    .object_types(var, scope)
                    .is_some_and(|types| resolver.all_subtypes(&types, SCHEDULE_CLASS));
                if is_schedule && droppable(var) {
                    calls.insert(node_address(node));
                }
            });
        }
        if calls.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if !calls.contains(&node_address(node)) {
                return true;
            }
            let Node::ExprMethodCall(call) = node else {
                return true;
            };
            let Some(mut fresh) = parse_expression(arena, &format!("(new \\{SCHEDULE_CLASS}())")) else {
                return true;
            };
            if let Some(leading) = call.var.as_ref().and_then(leading_token) {
                set_leading(arena, &mut fresh, leading.free_floating);
            }
            call.var = Some(fresh);
            changed = true;
            if let Some(method) = call.method.as_mut() {
                rename(arena, method, "add");
            }
            true
        });
        changed
    }
}

/// Whether the receiver's evaluation can go: a pure expression, or a `new` with pure arguments, which only builds
/// the Schedule with() ignores.
fn droppable(mut receiver: &Node<'_>) -> bool {
    while let Node::ExprBrackets(brackets) = receiver {
        let Some(inner) = brackets.expr.as_ref() else {
            break;
        };
        receiver = inner;
    }
    let Node::ExprNew(new_expr) = receiver else {
        return sideeffect::pure(Some(receiver));
    };
    new_expr
        .args
        .iter()
        .flat_map(|arguments| arguments.iter())
        .all(|argument| matches!(argument, Node::Argument(typed) if sideeffect::pure(typed.expr.as_ref())))
}

#[cfg(test)]
mod tests {
    use super::ScheduleWithToAdd;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&ScheduleWithToAdd::default(), source, expected);
    }

    #[test]
    fn replaces_with_on_a_new_schedule() {
        check(
            r#"<?php
use Symfony\Component\Scheduler\RecurringMessage;
use Symfony\Component\Scheduler\Schedule;
final class WithToAdd
{
    public function getSchedule(RecurringMessage $recurringMessage): Schedule
    {
        return (new Schedule())->with($recurringMessage);
    }
}"#,
            r#"<?php
use Symfony\Component\Scheduler\RecurringMessage;
use Symfony\Component\Scheduler\Schedule;
final class WithToAdd
{
    public function getSchedule(RecurringMessage $recurringMessage): Schedule
    {
        return (new \Symfony\Component\Scheduler\Schedule())->add($recurringMessage);
    }
}"#,
        );
    }

    #[test]
    fn replaces_with_on_a_typed_variable() {
        check(
            r#"<?php
use Symfony\Component\Scheduler\Schedule;
function run(Schedule $schedule, $message)
{
    return $schedule->with($message);
}"#,
            r#"<?php
use Symfony\Component\Scheduler\Schedule;
function run(Schedule $schedule, $message)
{
    return (new \Symfony\Component\Scheduler\Schedule())->add($message);
}"#,
        );
    }

    #[test]
    fn leaves_with_on_a_receiver_with_side_effects_untouched() {
        check(
            r#"<?php
final class Provider
{
    public function run($message)
    {
        return $this->createSchedule()->with($message);
    }
    private function createSchedule(): \Symfony\Component\Scheduler\Schedule
    {
        return new \Symfony\Component\Scheduler\Schedule();
    }
}"#,
            r#"<?php
final class Provider
{
    public function run($message)
    {
        return $this->createSchedule()->with($message);
    }
    private function createSchedule(): \Symfony\Component\Scheduler\Schedule
    {
        return new \Symfony\Component\Scheduler\Schedule();
    }
}"#,
        );
    }

    #[test]
    fn leaves_with_of_another_class_untouched() {
        check(
            r#"<?php
final class SomeCollection
{
    public function with($item): self
    {
        return $this;
    }
}
function run(SomeCollection $someCollection, $item)
{
    return $someCollection->with($item);
}"#,
            r#"<?php
final class SomeCollection
{
    public function with($item): self
    {
        return $this;
    }
}
function run(SomeCollection $someCollection, $item)
{
    return $someCollection->with($item);
}"#,
        );
    }
}
