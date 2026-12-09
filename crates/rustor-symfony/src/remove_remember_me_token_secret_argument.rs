//! Drops the secret argument Symfony 7.2 deprecated on the RememberMeToken constructor - port of Rector's
//! RemoveRememberMeTokenSecretArgumentRector.

use php_parser::ast::Node;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::paramremove::remove_items;
use rustor_base::rule::internal::symfony::{is_name, plain_arguments};

const REMEMBER_ME_TOKEN_CLASS: &str = "Symfony\\Component\\Security\\Core\\Authentication\\Token\\RememberMeToken";

/// Turns `new RememberMeToken($user, 'main', $secret)` into `new RememberMeToken($user, 'main')`.
pub struct RemoveRememberMeTokenSecretArgument;

impl Rule for RemoveRememberMeTokenSecretArgument {
    fn name(&self) -> &'static str {
        "remove-remember-me-token-secret-argument"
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
            if !(arguments.len() == 3) || !is_name(class, REMEMBER_ME_TOKEN_CLASS) || !plain_arguments(arguments) {
                return true;
            }
            let drop = [2];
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
    use super::RemoveRememberMeTokenSecretArgument;
    use rustor_base::testing::assert_rule;

    #[test]
    fn removes_the_secret_argument() {
        assert_rule(
            &RemoveRememberMeTokenSecretArgument,
            "<?php
use Symfony\\Component\\Security\\Core\\Authentication\\Token\\RememberMeToken;
new RememberMeToken($user, 'main', $secret);",
            "<?php
use Symfony\\Component\\Security\\Core\\Authentication\\Token\\RememberMeToken;
new RememberMeToken($user, 'main');",
        );
    }

    #[test]
    fn leaves_the_two_argument_signature_untouched() {
        let source = "<?php
use Symfony\\Component\\Security\\Core\\Authentication\\Token\\RememberMeToken;
new RememberMeToken($user, 'main');";
        assert_rule(&RemoveRememberMeTokenSecretArgument, source, source);
    }
}
