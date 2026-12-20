//! Passes the interval of a DBAL platform date arithmetic expression as a
//! numeric string instead of the int doctrine/dbal 3.4 deprecated.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::{arguments, is_method};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::scope::{self, Scope};
use rustor_base::rule::internal::snippet;
use rustor_base::rule::internal::types::Types;

const ABSTRACT_PLATFORM_CLASS: &str = "Doctrine\\DBAL\\Platforms\\AbstractPlatform";
const PLATFORMS_NAMESPACE: &str = "doctrine\\dbal\\platforms\\";

const DATE_INTERVAL_METHODS: [&str; 16] = [
    "getDateAddSecondsExpression",
    "getDateSubSecondsExpression",
    "getDateAddMinutesExpression",
    "getDateSubMinutesExpression",
    "getDateAddHourExpression",
    "getDateSubHourExpression",
    "getDateAddDaysExpression",
    "getDateSubDaysExpression",
    "getDateAddWeeksExpression",
    "getDateSubWeeksExpression",
    "getDateAddMonthExpression",
    "getDateSubMonthExpression",
    "getDateAddQuartersExpression",
    "getDateSubQuartersExpression",
    "getDateAddYearsExpression",
    "getDateSubYearsExpression",
];

/// Turns `$platform->getDateAddDaysExpression('created_at', 5)` into
/// `->getDateAddDaysExpression('created_at', '5')` when the receiver is proven a
/// DBAL platform: AbstractPlatform or a proven subclass, or one of DBAL's own
/// `*Platform` classes.
#[derive(Default)]
pub struct DateIntervalIntToNumericString {
    class_registry: Option<Arc<Registry>>,
}

impl DateIntervalIntToNumericString {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        DateIntervalIntToNumericString {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for DateIntervalIntToNumericString {
    fn name(&self) -> &'static str {
        "doctrine-date-interval-int-to-numeric-string"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        // interval arguments to rewrite, by argument address, with their value
        let mut intervals: HashMap<usize, i64> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = context.object_types(tree, self.class_registry.as_deref());
            scope::walk(tree, &mut |node, scope| {
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                if !is_method(call, &DATE_INTERVAL_METHODS) {
                    return;
                }
                let Some(arguments) = arguments(call.args.as_deref()) else {
                    return;
                };
                let Some(interval) = arguments.get(1) else {
                    return;
                };
                let Some(Node::ScalarLnumber(number)) = interval.expr.as_ref() else {
                    return;
                };
                let Some(value) = parse_int(text(number.value)) else {
                    return;
                };
                if call.var.as_ref().is_some_and(|var| is_platform(&resolver, var, scope)) {
                    intervals.insert(std::ptr::from_ref(*interval) as usize, value);
                }
            });
        }
        if intervals.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            if let Node::Argument(argument) = node
                && let Some(value) = intervals.get(&(std::ptr::from_ref(&**argument) as usize))
                && let Some(number) = argument.expr.as_ref()
                && let Some(literal) = snippet::parse_expression(arena, &format!("'{value}'"))
            {
                argument.expr = Some(snippet::replacement(arena, literal, number));
            }
            true
        });
        true
    }
}

/// Proves expr an instance of a DBAL platform.
fn is_platform<'t, 'a>(resolver: &Types<'_>, expr: &Node<'_>, scope: &Scope<'t, 'a>) -> bool {
    let Some(names) = resolver.object_types(expr, scope) else {
        return false;
    };
    !names.is_empty()
        && names
            .iter()
            .all(|name| resolver.is_subtype(name, ABSTRACT_PLATFORM_CLASS) || is_dbal_platform(name))
}

/// Whether name is one of DBAL's own `Doctrine\DBAL\Platforms\*Platform`
/// classes, all of which extend AbstractPlatform; vendor/ is never scanned, so
/// the hierarchy is not seen.
fn is_dbal_platform(name: &str) -> bool {
    let lowered = name.strip_prefix('\\').unwrap_or(name).to_lowercase();
    lowered
        .strip_prefix(PLATFORMS_NAMESPACE)
        .is_some_and(|local| !local.contains('\\') && local.ends_with("platform"))
}

/// Reads an integer literal the way Go's `strconv.ParseInt(text, 0, 64)` does:
/// a `0x`, `0o`, `0b` or bare `0` prefix picks the base, underscores separate
/// digits.
fn parse_int(literal: &str) -> Option<i64> {
    let digits = literal.replace('_', "");
    let lowered = digits.to_lowercase();
    let (radix, body) = if let Some(body) = lowered.strip_prefix("0x") {
        (16, body)
    } else if let Some(body) = lowered.strip_prefix("0o") {
        (8, body)
    } else if let Some(body) = lowered.strip_prefix("0b") {
        (2, body)
    } else if lowered.len() > 1 && lowered.starts_with('0') {
        (8, &lowered[1..])
    } else {
        (10, lowered.as_str())
    };
    if body.is_empty() || !body.chars().all(|digit| digit.is_digit(radix)) {
        return None;
    }
    i64::from_str_radix(body, radix).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{assert_rule, with_root};

    fn check(source: &str, expected: &str) {
        let mut registry = Registry::new();
        with_root(source, |_, root| registry.collect(root));
        assert_rule(
            &DateIntervalIntToNumericString::with_registry(Arc::new(registry)),
            source,
            expected,
        );
    }

    #[test]
    fn passes_an_int_interval_as_a_string() {
        check(
            r#"<?php
use Doctrine\DBAL\Platforms\AbstractPlatform;
use Doctrine\DBAL\Platforms\MySQLPlatform;

function run(AbstractPlatform $platform, MySQLPlatform $mySQLPlatform): array
{
    return [
        $platform->getDateAddDaysExpression('created_at', 5),
        $mySQLPlatform->getDateSubHourExpression('created_at', 0x10),
    ];
}"#,
            r#"<?php
use Doctrine\DBAL\Platforms\AbstractPlatform;
use Doctrine\DBAL\Platforms\MySQLPlatform;

function run(AbstractPlatform $platform, MySQLPlatform $mySQLPlatform): array
{
    return [
        $platform->getDateAddDaysExpression('created_at', '5'),
        $mySQLPlatform->getDateSubHourExpression('created_at', '16'),
    ];
}"#,
        );
    }

    #[test]
    fn skips_a_non_literal_interval_and_another_receiver() {
        check(
            r#"<?php
use Doctrine\DBAL\Platforms\AbstractPlatform;

function run(AbstractPlatform $platform, int $days, $someObject, \Doctrine\DBAL\Platforms\Keywords\KeywordsPlatform $keywords): array
{
    return [
        $platform->getDateAddDaysExpression('created_at', $days),
        $platform->getDateAddDaysExpression('created_at', '5'),
        $someObject->getDateAddDaysExpression('created_at', 5),
        $keywords->getDateAddDaysExpression('created_at', 5),
    ];
}"#,
            r#"<?php
use Doctrine\DBAL\Platforms\AbstractPlatform;

function run(AbstractPlatform $platform, int $days, $someObject, \Doctrine\DBAL\Platforms\Keywords\KeywordsPlatform $keywords): array
{
    return [
        $platform->getDateAddDaysExpression('created_at', $days),
        $platform->getDateAddDaysExpression('created_at', '5'),
        $someObject->getDateAddDaysExpression('created_at', 5),
        $keywords->getDateAddDaysExpression('created_at', 5),
    ];
}"#,
        );
    }
}
