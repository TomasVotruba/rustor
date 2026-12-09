//! Drops the event dispatcher argument Symfony 8.2 removed from the Firewall constructor - port of Rector's
//! RemoveFirewallDispatcherArgumentRector.

use php_parser::ast::Node;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::paramremove::remove_items;
use rustor_base::rule::internal::symfony::{is_name, plain_arguments};

/// The exact class: the FirewallListener child takes a logout URL generator as its second argument.
const FIREWALL_CLASS: &str = "Symfony\\Component\\Security\\Http\\Firewall";

/// Turns `new Firewall($map, $dispatcher)` into `new Firewall($map)`.
pub struct RemoveFirewallDispatcherArgument;

impl Rule for RemoveFirewallDispatcherArgument {
    fn name(&self) -> &'static str {
        "remove-firewall-dispatcher-argument"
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
            if !(arguments.len() == 2) || !is_name(class, FIREWALL_CLASS) || !plain_arguments(arguments) {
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
    use super::RemoveFirewallDispatcherArgument;
    use rustor_base::testing::assert_rule;

    #[test]
    fn removes_the_dispatcher_argument() {
        assert_rule(
            &RemoveFirewallDispatcherArgument,
            "<?php
use Symfony\\Component\\Security\\Http\\Firewall;
new Firewall($map, $dispatcher);",
            "<?php
use Symfony\\Component\\Security\\Http\\Firewall;
new Firewall($map);",
        );
    }

    #[test]
    fn leaves_the_firewall_listener_child_untouched() {
        let source = "<?php
use Symfony\\Bundle\\SecurityBundle\\EventListener\\FirewallListener;
new FirewallListener($map, $logoutUrlGenerator);";
        assert_rule(&RemoveFirewallDispatcherArgument, source, source);
    }

    #[test]
    fn leaves_a_named_argument_untouched() {
        let source = "<?php
use Symfony\\Component\\Security\\Http\\Firewall;
new Firewall($map, dispatcher: $dispatcher);";
        assert_rule(&RemoveFirewallDispatcherArgument, source, source);
    }
}
