//! Drops the event dispatcher argument Symfony 8.2 removed from the FirewallListener constructors - port of
//! Rector's RemoveFirewallListenerDispatcherArgumentRector.

use php_parser::ast::Node;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::paramremove::remove_items;
use rustor_base::rule::internal::symfony::{is_name, plain_arguments};

const LISTENER_CLASSES: &[&str] = &[
    "Symfony\\Bundle\\SecurityBundle\\EventListener\\FirewallListener",
    "Symfony\\Bundle\\SecurityBundle\\Debug\\TraceableFirewallListener",
];

/// Turns `new FirewallListener($map, $dispatcher, $logoutUrlGenerator)` into
/// `new FirewallListener($map, $logoutUrlGenerator)`; the current signature takes two arguments, so a third
/// means the dispatcher is still passed.
pub struct RemoveFirewallListenerDispatcherArgument;

impl Rule for RemoveFirewallListenerDispatcherArgument {
    fn name(&self) -> &'static str {
        "remove-firewall-listener-dispatcher-argument"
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
            if !(arguments.len() == 3)
                || !LISTENER_CLASSES.iter().any(|listener| is_name(class, listener))
                || !plain_arguments(arguments)
            {
                return true;
            }
            let drop = [1];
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
    use super::RemoveFirewallListenerDispatcherArgument;
    use rustor_base::testing::assert_rule;

    #[test]
    fn removes_the_dispatcher_argument() {
        assert_rule(
            &RemoveFirewallListenerDispatcherArgument,
            "<?php
use Symfony\\Bundle\\SecurityBundle\\EventListener\\FirewallListener;
new FirewallListener($map, $dispatcher, $logoutUrlGenerator);",
            "<?php
use Symfony\\Bundle\\SecurityBundle\\EventListener\\FirewallListener;
new FirewallListener($map, $logoutUrlGenerator);",
        );
    }

    #[test]
    fn removes_it_from_the_traceable_listener() {
        assert_rule(
            &RemoveFirewallListenerDispatcherArgument,
            "<?php
new \\Symfony\\Bundle\\SecurityBundle\\Debug\\TraceableFirewallListener($map, $dispatcher, $logoutUrlGenerator);",
            "<?php
new \\Symfony\\Bundle\\SecurityBundle\\Debug\\TraceableFirewallListener($map, $logoutUrlGenerator);",
        );
    }

    #[test]
    fn leaves_the_new_two_argument_signature_untouched() {
        let source = "<?php
use Symfony\\Bundle\\SecurityBundle\\EventListener\\FirewallListener;
new FirewallListener($map, $logoutUrlGenerator);";
        assert_rule(&RemoveFirewallListenerDispatcherArgument, source, source);
    }
}
