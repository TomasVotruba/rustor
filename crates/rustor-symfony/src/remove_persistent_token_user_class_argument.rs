//! Drops the user class argument Symfony 7.4 deprecated on the PersistentToken constructor - port of Rector's
//! RemovePersistentTokenUserClassArgumentRector.

use php_parser::ast::Node;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::paramremove::remove_items;
use rustor_base::rule::internal::symfony::{is_name, plain_arguments};

const PERSISTENT_TOKEN_CLASS: &str = "Symfony\\Component\\Security\\Core\\Authentication\\RememberMe\\PersistentToken";

/// Turns `new PersistentToken($class, $userIdentifier, $series, $tokenValue, $lastUsed)` into
/// `new PersistentToken($userIdentifier, $series, $tokenValue, $lastUsed)`: the old signature has the user class
/// as an extra first argument.
pub struct RemovePersistentTokenUserClassArgument;

impl Rule for RemovePersistentTokenUserClassArgument {
    fn name(&self) -> &'static str {
        "remove-persistent-token-user-class-argument"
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
            if !(arguments.len() > 4) || !is_name(class, PERSISTENT_TOKEN_CLASS) || !plain_arguments(arguments) {
                return true;
            }
            // keep the four arguments after the user class, as Rector does
            let drop: Vec<usize> = std::iter::once(0).chain(5..arguments.len()).collect();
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
    use super::RemovePersistentTokenUserClassArgument;
    use rustor_base::testing::assert_rule;

    #[test]
    fn removes_the_user_class_argument() {
        assert_rule(
            &RemovePersistentTokenUserClassArgument,
            "<?php
use Symfony\\Component\\Security\\Core\\Authentication\\RememberMe\\PersistentToken;
new PersistentToken('App\\Entity\\User', $userIdentifier, $series, $tokenValue, $lastUsed);",
            "<?php
use Symfony\\Component\\Security\\Core\\Authentication\\RememberMe\\PersistentToken;
new PersistentToken($userIdentifier, $series, $tokenValue, $lastUsed);",
        );
    }

    #[test]
    fn leaves_the_new_signature_untouched() {
        let source = "<?php
use Symfony\\Component\\Security\\Core\\Authentication\\RememberMe\\PersistentToken;
new PersistentToken($userIdentifier, $series, $tokenValue, $lastUsed);";
        assert_rule(&RemovePersistentTokenUserClassArgument, source, source);
    }

    #[test]
    fn leaves_named_arguments_untouched() {
        let source = "<?php
use Symfony\\Component\\Security\\Core\\Authentication\\RememberMe\\PersistentToken;
new PersistentToken('App\\Entity\\User', $userIdentifier, $series, $tokenValue, lastUsed: $lastUsed);";
        assert_rule(&RemovePersistentTokenUserClassArgument, source, source);
    }
}
