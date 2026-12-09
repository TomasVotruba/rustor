//! Replaces the `new \DateTime('...')` a method is called on with the matching
//! Carbon factory call - port of Rector's DateTimeMethodCallToCarbonRector:
//! `(new \DateTime('today +20 day'))->format('Y-m-d')` becomes
//! `(\Carbon\Carbon::today()->addDays(20))->format('Y-m-d')`.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::carboncall;
use rustor_base::rule::internal::nodewalk;

/// Migrates DateTime receivers of method calls to Carbon.
#[derive(Default)]
pub struct DateTimeMethodCallToCarbon;

impl Rule for DateTimeMethodCallToCarbon {
    fn name(&self) -> &'static str {
        "date-time-method-call-to-carbon"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            let Node::ExprMethodCall(call) = node else {
                return true;
            };
            // the receiver is bracketed, except on PHP 8.4 where it need not be
            let mut slot = &mut call.var;
            if let Some(Node::ExprBrackets(brackets)) = slot {
                slot = &mut brackets.expr;
            }
            let Some(receiver @ Node::ExprNew(new_expr)) = slot.as_ref() else {
                return true;
            };
            let Some(class_name) = carboncall::carbon_class(new_expr) else {
                return true;
            };
            let Some(text) = carboncall::single_string(new_expr.args.as_deref().unwrap_or_default()) else {
                return true;
            };
            if let Some(carbon_call) = carboncall::from_date_time_string(arena, class_name, text, receiver) {
                *slot = Some(carbon_call);
                changed = true;
            }
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::DateTimeMethodCallToCarbon;
    use php_parser::ast::Arena;
    use php_parser::version::Version;
    use php_parser::{Config, parse};
    use rustor_base::rector::{FileContext, Rule};

    fn check(source: &str, expected: &str) {
        let arena = Arena::new();
        let config = Config {
            version: Some(Version::new(8, 4)),
        };
        let result = parse(&arena, source.as_bytes(), config).expect("supported version");
        assert!(result.errors.is_empty(), "parse errors: {:?}", result.errors);
        let mut root = result.root.expect("root node");
        let context = FileContext::new(&arena, &mut root);
        let before = rustor_base::testing::print(&root);
        let changed = DateTimeMethodCallToCarbon.apply(&mut root, &context);
        let after = rustor_base::testing::print(&root);
        assert!(changed || before == after, "changed the tree but returned false");
        assert_eq!(after, expected);
    }

    #[test]
    fn replaces_the_date_time_receiver() {
        check(
            r"<?php $date = (new \DateTime('today +20 day'))->format('Y-m-d');",
            r"<?php $date = (\Carbon\Carbon::today()->addDays(20))->format('Y-m-d');",
        );
    }

    #[test]
    fn maps_the_immutable_class_to_carbon_immutable() {
        check(
            r"<?php $date = (new \DateTimeImmutable('today +20 day'))->format('Y-m-d');",
            r"<?php $date = (\Carbon\CarbonImmutable::today()->addDays(20))->format('Y-m-d');",
        );
    }

    #[test]
    fn replaces_an_unbracketed_receiver() {
        check(
            r"<?php $date = new \DateTime('tomorrow')->format('Y-m-d');",
            r"<?php $date = \Carbon\Carbon::tomorrow()->format('Y-m-d');",
        );
    }

    #[test]
    fn keeps_an_argumentless_receiver() {
        let source = r"<?php $date = (new \DateTime())->format('Y-m-d');";
        check(source, source);
    }

    #[test]
    fn keeps_a_receiver_of_another_class() {
        let source = r"<?php $date = (new \App\DateTime('today'))->format('Y-m-d');";
        check(source, source);
    }

    #[test]
    fn keeps_a_new_not_called_on() {
        let source = r"<?php $date = new \DateTime('today');";
        check(source, source);
    }
}
