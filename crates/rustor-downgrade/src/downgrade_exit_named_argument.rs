//! Drops the argument name from an `exit()` or `die()` call, which only became a function taking named arguments
//! in PHP 8.4.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::global_call_mut;
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token, set_leading_trivia};

/// Replaces `exit(status: 1)` with `exit(1)`.
pub struct DowngradeExitNamedArgument;

impl Rule for DowngradeExitNamedArgument {
    fn name(&self) -> &'static str {
        "downgrade-exit-named-argument"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["exit", "die"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Some((call, _)) = global_call_mut(node, &["exit", "die"]) else {
                return true;
            };
            let Some([Node::Argument(argument)]) = call.args.as_deref_mut() else {
                return true;
            };
            let (Some(name), Some(expr)) = (&argument.name, &mut argument.expr) else {
                return true;
            };
            if let Some(name_leading) = leading_token(name)
                && leading_token(expr).is_some()
            {
                set_leading_trivia(arena, expr, name_leading.free_floating);
            }
            argument.name = None;
            argument.colon_tkn = None;
            changed = true;
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeExitNamedArgument;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradeExitNamedArgument, Version::new(8, 5), source, expected);
    }

    #[test]
    fn drops_the_name_of_a_root_qualified_exit() {
        check("<?php\n\\exit(status: getStatus());", "<?php\n\\exit(getStatus());");
    }

    #[test]
    fn drops_the_name_of_an_unqualified_exit_and_die() {
        check(
            "<?php\nexit(status: 1);\ndie(status: 'failure');",
            "<?php\nexit(1);\ndie('failure');",
        );
    }

    #[test]
    fn drops_the_name_of_a_root_qualified_die() {
        check("<?php\n\\die(status: 'failure');", "<?php\n\\die('failure');");
    }

    #[test]
    fn skips_a_positional_argument() {
        check("<?php\nexit(1);\ndie('failure');", "<?php\nexit(1);\ndie('failure');");
    }

    #[test]
    fn skips_another_function() {
        check("<?php\ncustom(status: 1);", "<?php\ncustom(status: 1);");
    }
}
