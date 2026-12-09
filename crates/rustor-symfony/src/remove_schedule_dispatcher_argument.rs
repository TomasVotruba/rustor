//! Drops the event dispatcher argument Symfony 8.2 removed from the Schedule constructor - port of Rector's
//! RemoveScheduleDispatcherArgumentRector.

use php_parser::ast::Node;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::paramremove::remove_items;
use rustor_base::rule::internal::symfony::{is_name, plain_arguments};

const SCHEDULE_CLASS: &str = "Symfony\\Component\\Scheduler\\Schedule";

/// Turns `new Schedule($dispatcher)` into `new Schedule()`.
pub struct RemoveScheduleDispatcherArgument;

impl Rule for RemoveScheduleDispatcherArgument {
    fn name(&self) -> &'static str {
        "remove-schedule-dispatcher-argument"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::ExprNew(new_expr) = node else {
                return true;
            };
            let arguments = new_expr.args.as_deref().unwrap_or_default();
            let class = new_expr.class.as_ref().and_then(resolved_name).unwrap_or_default();
            if !(arguments.len() == 1) || !is_name(class, SCHEDULE_CLASS) || !plain_arguments(arguments) {
                return true;
            }
            let drop = [0];
            changed = true;
            remove_items(
                arena,
                &mut new_expr.args,
                &mut new_expr.separator_tkns,
                &mut new_expr.close_parenthesis_tkn,
                &drop,
            );
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::RemoveScheduleDispatcherArgument;
    use rustor_base::testing::assert_rule;

    #[test]
    fn removes_the_dispatcher_argument() {
        assert_rule(
            &RemoveScheduleDispatcherArgument,
            "<?php
use Symfony\\Component\\Scheduler\\Schedule;
new Schedule($dispatcher);",
            "<?php
use Symfony\\Component\\Scheduler\\Schedule;
new Schedule();",
        );
    }

    #[test]
    fn leaves_a_schedule_without_arguments_untouched() {
        let source = "<?php
use Symfony\\Component\\Scheduler\\Schedule;
new Schedule();";
        assert_rule(&RemoveScheduleDispatcherArgument, source, source);
    }

    #[test]
    fn leaves_another_class_untouched() {
        let source = "<?php
new Schedule($dispatcher);";
        assert_rule(&RemoveScheduleDispatcherArgument, source, source);
    }
}
