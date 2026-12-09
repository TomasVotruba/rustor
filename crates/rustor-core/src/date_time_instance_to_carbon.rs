//! Replaces `new \DateTime(...)` and `new \DateTimeImmutable(...)` with the
//! matching Carbon factory call - port of Rector's
//! DateTimeInstanceToCarbonRector. No argument becomes `::now()`; a plain
//! string argument is read into keyword and offset calls, like
//! `\Carbon\Carbon::today()->addDays(5)`, falling back to `::parse()`.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::carboncall;
use rustor_base::rule::internal::nodewalk;

/// Migrates DateTime instances to Carbon.
#[derive(Default)]
pub struct DateTimeInstanceToCarbon;

impl Rule for DateTimeInstanceToCarbon {
    fn name(&self) -> &'static str {
        "date-time-instance-to-carbon"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        nodewalk::replace(root, &mut |node| {
            let Node::ExprNew(new_expr) = &*node else {
                return None;
            };
            let class_name = carboncall::carbon_class(new_expr)?;
            let arguments = new_expr.args.as_deref().unwrap_or_default();
            let replacement = if arguments.is_empty() {
                Some(carboncall::static_call(arena, class_name, "now", node, vec![]))
            } else {
                let text = carboncall::single_string(arguments)?;
                carboncall::from_date_time_string(arena, class_name, text, node)
            };
            changed |= replacement.is_some();
            replacement
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::DateTimeInstanceToCarbon;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&DateTimeInstanceToCarbon, source, expected);
    }

    #[test]
    fn turns_an_argumentless_instance_into_now() {
        check(
            r"<?php namespace App; $date = new \DateTime();",
            r"<?php namespace App; $date = \Carbon\Carbon::now();",
        );
    }

    #[test]
    fn turns_an_instance_without_parentheses_into_now() {
        check(r"<?php $date = new DateTime;", r"<?php $date = \Carbon\Carbon::now();");
    }

    #[test]
    fn maps_the_immutable_class_to_carbon_immutable() {
        check(
            r"<?php $date = new \DateTimeImmutable('now');",
            r"<?php $date = \Carbon\CarbonImmutable::now();",
        );
    }

    #[test]
    fn reads_an_imported_class() {
        check(
            r"<?php namespace App; use DateTime; $date = new DateTime('tomorrow');",
            r"<?php namespace App; use DateTime; $date = \Carbon\Carbon::tomorrow();",
        );
    }

    #[test]
    fn turns_offsets_into_add_and_sub_calls() {
        check(
            r"<?php $a = new \DateTime('+5 seconds'); $b = new \DateTime('today - 5 day'); $c = new \DateTime('today +7day');",
            r"<?php $a = \Carbon\Carbon::now()->addSeconds(5); $b = \Carbon\Carbon::today()->subDays(5); $c = \Carbon\Carbon::today()->addDays(7);",
        );
    }

    #[test]
    fn parses_what_keywords_and_offsets_do_not_cover() {
        check(
            r"<?php $a = new \DateTime('next week'); $b = new \DateTime('tomorrow 12:00'); $c = new \DateTime('2024-07-30 11:12:13');",
            r"<?php $a = \Carbon\Carbon::parse('next week'); $b = \Carbon\Carbon::parse('12:00 tomorrow'); $c = \Carbon\Carbon::parse('2024-07-30 11:12:13');",
        );
    }

    #[test]
    fn keeps_the_offsets_around_a_parse() {
        check(
            r"<?php $date = new \DateTime('yesterday noon +2 hours');",
            r"<?php $date = \Carbon\Carbon::parse('noon yesterday')->addHours(2);",
        );
    }

    #[test]
    fn keeps_a_namespaced_date_time_class() {
        let source = r"<?php namespace App; $date = new DateTime('today');";
        check(source, source);
    }

    #[test]
    fn keeps_a_non_literal_argument() {
        let source = r"<?php $date = new \DateTime($value);";
        check(source, source);
    }

    #[test]
    fn keeps_an_interpolated_string() {
        let source = r#"<?php $date = new \DateTime("+$days days");"#;
        check(source, source);
    }

    #[test]
    fn keeps_a_timezone_argument() {
        let source = r"<?php $date = new \DateTime('today', $timezone);";
        check(source, source);
    }
}
