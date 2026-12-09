//! Drops the boolean `eraseCredentials` argument Symfony 8.1 removed from AuthenticatorManager.

use php_parser::ast::Node;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{identifier_name, is_boolean_constant};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::paramremove::remove_items;
use rustor_base::rule::internal::symfony::is_name;

const AUTHENTICATOR_MANAGER_CLASS: &str = "Symfony\\Component\\Security\\Http\\Authentication\\AuthenticatorManager";

/// Removes a true/false `eraseCredentials:` or `exposeSecurityErrors:` argument, else a true/false sixth positional
/// argument, from `new AuthenticatorManager(...)`.
pub struct RemoveEraseCredentialsFromAuthenticatorManager;

impl Rule for RemoveEraseCredentialsFromAuthenticatorManager {
    fn name(&self) -> &'static str {
        "remove-erase-credentials-from-authenticator-manager"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::ExprNew(new_expr) = node else {
                return true;
            };
            let class = new_expr.class.as_ref().and_then(resolved_name).unwrap_or_default();
            if !is_name(class, AUTHENTICATOR_MANAGER_CLASS) {
                return true;
            }
            let arguments = new_expr.args.as_deref().unwrap_or_default();
            let mut drop: Vec<usize> = arguments
                .iter()
                .enumerate()
                .filter(|(_, argument)| {
                    matches!(argument, Node::Argument(argument)
                        if identifier_name(argument.name.as_ref())
                            .is_some_and(|name| name == "exposeSecurityErrors" || name == "eraseCredentials")
                            && is_boolean(argument.expr.as_ref()))
                })
                .map(|(index, _)| index)
                .collect();
            if drop.is_empty()
                && let Some(Node::Argument(argument)) = arguments.get(5)
                && is_boolean(argument.expr.as_ref())
            {
                drop.push(5);
            }
            if !drop.is_empty() {
                changed = true;
                remove_items(
                    arena,
                    &mut new_expr.args,
                    &mut new_expr.separator_tkns,
                    &mut new_expr.close_parenthesis_tkn,
                    &drop,
                );
            }
            true
        });
        changed
    }
}

fn is_boolean(expr: Option<&Node<'_>>) -> bool {
    matches!(expr, Some(Node::ExprConstFetch(constant)) if is_boolean_constant(constant))
}

#[cfg(test)]
mod tests {
    use super::RemoveEraseCredentialsFromAuthenticatorManager;
    use rustor_base::testing::assert_rule;

    #[test]
    fn removes_the_sixth_boolean_argument() {
        assert_rule(
            &RemoveEraseCredentialsFromAuthenticatorManager,
            "<?php
use Symfony\\Component\\Security\\Http\\Authentication\\AuthenticatorManager;
new AuthenticatorManager(
    $authenticators,
    $tokenStorage,
    $eventDispatcher,
    $firewallName,
    null,
    true
);",
            "<?php
use Symfony\\Component\\Security\\Http\\Authentication\\AuthenticatorManager;
new AuthenticatorManager(
    $authenticators,
    $tokenStorage,
    $eventDispatcher,
    $firewallName,
    null
);",
        );
    }

    #[test]
    fn removes_the_named_erasecredentials_argument() {
        assert_rule(
            &RemoveEraseCredentialsFromAuthenticatorManager,
            "<?php
use Symfony\\Component\\Security\\Http\\Authentication\\AuthenticatorManager;
new AuthenticatorManager(
    authenticators: $authenticators,
    firewallName: $firewallName,
    eraseCredentials: false
);",
            "<?php
use Symfony\\Component\\Security\\Http\\Authentication\\AuthenticatorManager;
new AuthenticatorManager(
    authenticators: $authenticators,
    firewallName: $firewallName
);",
        );
    }

    #[test]
    fn leaves_a_security_level_argument_untouched() {
        let source = "<?php
use Symfony\\Component\\Security\\Http\\Authentication\\AuthenticatorManager;
use Symfony\\Component\\Security\\Http\\Authentication\\ExposeSecurityLevel;
new AuthenticatorManager($authenticators, $tokenStorage, $eventDispatcher, $firewallName, null, ExposeSecurityLevel::All);";
        assert_rule(&RemoveEraseCredentialsFromAuthenticatorManager, source, source);
    }

    #[test]
    fn leaves_another_class_untouched() {
        let source = "<?php
new OtherManager($authenticators, $tokenStorage, $eventDispatcher, $firewallName, null, true);";
        assert_rule(&RemoveEraseCredentialsFromAuthenticatorManager, source, source);
    }
}
