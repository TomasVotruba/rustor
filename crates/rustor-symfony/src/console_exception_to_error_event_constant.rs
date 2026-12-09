//! Replaces the console.exception event with console.error - port of Rector's
//! ConsoleExceptionToErrorEventConstantRector.

use php_parser::ast::Node;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::string_value;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{leading_token, replace};
use rustor_base::rule::internal::symfony::class_constant;

const CONSOLE_EVENTS_CLASS: &str = "Symfony\\Component\\Console\\ConsoleEvents";

/// Replaces the 'console.exception' string and `ConsoleEvents::EXCEPTION` with
/// `\Symfony\Component\Console\ConsoleEvents::ERROR`.
pub struct ConsoleExceptionToErrorEventConstant;

impl Rule for ConsoleExceptionToErrorEventConstant {
    fn name(&self) -> &'static str {
        "console-exception-to-error-event-constant"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        replace(root, &mut |node| {
            let matched = match node {
                Node::ScalarString(_) => string_value(node).is_some_and(|value| value == b"console.exception"),
                Node::ExprClassConstFetch(fetch) => {
                    let resolved = fetch.class.as_ref().and_then(resolved_name).unwrap_or_default();
                    identifier_name(fetch.r#const.as_ref()) == Some("EXCEPTION")
                        && resolved
                            .strip_prefix('\\')
                            .unwrap_or(resolved)
                            .eq_ignore_ascii_case(CONSOLE_EVENTS_CLASS)
                }
                _ => false,
            };
            if !matched {
                return None;
            }
            let mut replacement = class_constant(arena, CONSOLE_EVENTS_CLASS, "ERROR");
            let trivia = leading_token(node).and_then(|leading| leading.free_floating);
            rustor_base::rule::internal::nodewalk::set_leading_trivia(arena, &mut replacement, trivia);
            changed = true;
            Some(replacement)
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::ConsoleExceptionToErrorEventConstant;
    use rustor_base::testing::assert_rule;

    #[test]
    fn replaces_the_string_and_the_constant() {
        assert_rule(
            &ConsoleExceptionToErrorEventConstant,
            "<?php
return [
    'console.exception' => 'onException',
    \\Symfony\\Component\\Console\\ConsoleEvents::EXCEPTION => 'onException',
];",
            "<?php
return [
    \\Symfony\\Component\\Console\\ConsoleEvents::ERROR => 'onException',
    \\Symfony\\Component\\Console\\ConsoleEvents::ERROR => 'onException',
];",
        );
    }

    #[test]
    fn resolves_an_imported_class() {
        assert_rule(
            &ConsoleExceptionToErrorEventConstant,
            "<?php
use Symfony\\Component\\Console\\ConsoleEvents;
$dispatcher->addListener(ConsoleEvents::EXCEPTION, $listener);",
            "<?php
use Symfony\\Component\\Console\\ConsoleEvents;
$dispatcher->addListener(\\Symfony\\Component\\Console\\ConsoleEvents::ERROR, $listener);",
        );
    }

    #[test]
    fn skips_other_events_and_classes() {
        let source = "<?php
$events = ['console.error', \\App\\Events::EXCEPTION, \\Symfony\\Component\\Console\\ConsoleEvents::TERMINATE];";
        assert_rule(&ConsoleExceptionToErrorEventConstant, source, source);
    }
}
