//! Casts string, `env()` and `config()` values passed to the Carbon `add*()` methods to int, as Carbon 3 throws a
//! `TypeError` on a string - port of Rector's AddUnitStringArgToIntRector.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{ExprMethodCall, Node};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::carbontype::is_carbon_or_null;
use rustor_base::rule::internal::cast::cast_int;
use rustor_base::rule::internal::nodeutil::{identifier_name, name_text, node_id};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::scope;
use rustor_base::rule::internal::types::Types;

/// Quarters are left out, Carbon 2 multiplies them before the cast.
const UNITS: &[&str] = &["second", "minute", "hour", "day", "weekday", "week", "month", "year"];

const OVERFLOW_SUFFIXES: &[&str] = &["", "nooverflow", "withnooverflow", "withoutoverflow"];

/// Turns `$date->addMinutes(config('session.lifetime'))` into `$date->addMinutes((int) config('session.lifetime'))`.
#[derive(Default)]
pub struct AddUnitStringArgToInt {
    class_registry: Option<Arc<Registry>>,
}

impl AddUnitStringArgToInt {
    /// Also reads the classes and types other files declare.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        AddUnitStringArgToInt {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for AddUnitStringArgToInt {
    fn name(&self) -> &'static str {
        "add-unit-string-arg-to-int"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["->add"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut picked = HashSet::new();
        {
            let tree = &*root;
            let types = context.object_types(tree, self.class_registry.as_deref());
            scope::walk(tree, &mut |node, scope| {
                if let Node::ExprMethodCall(call) = node
                    && identifier_name(call.method.as_ref()).is_some_and(is_add_unit)
                    && first_value(call).is_some_and(|value| is_string_or_setting(value, &types))
                    && call
                        .var
                        .as_ref()
                        .is_some_and(|var| is_carbon_or_null(&types, var, scope))
                {
                    picked.insert(node_id(node));
                }
            });
        }
        if picked.is_empty() {
            return false;
        }

        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            if picked.contains(&node_id(node))
                && let Node::ExprMethodCall(call) = node
                && let Some(Node::Argument(argument)) = call.args.as_mut().and_then(|args| args.first_mut())
                && let Some(value) = argument.expr.take()
            {
                argument.expr = Some(cast_int(arena, value));
            }
            true
        });
        true
    }
}

/// Only add*(), as sub*() negates the value and turns it into a number.
fn is_add_unit(method_name: &str) -> bool {
    let method_name = method_name.to_ascii_lowercase();
    let Some(unit) = method_name.strip_prefix("add") else {
        return false;
    };
    UNITS.iter().any(|name| {
        unit.strip_prefix(name)
            .is_some_and(|rest| OVERFLOW_SUFFIXES.contains(&rest.strip_prefix('s').unwrap_or(rest)))
    })
}

/// The value of the first argument, unless it is unpacked.
fn first_value<'t, 'a>(call: &'t ExprMethodCall<'a>) -> Option<&'t Node<'a>> {
    match call.args.as_deref()?.first()? {
        Node::Argument(argument) if argument.variadic_tkn.is_none() => argument.expr.as_ref(),
        _ => None,
    }
}

fn is_string_or_setting(value: &Node<'_>, types: &Types<'_>) -> bool {
    match value {
        Node::ExprFunctionCall(call)
            if call.function.as_ref().is_some_and(|name| {
                let name = name_text(name);
                let name = name.strip_prefix('\\').unwrap_or(&name);
                name.eq_ignore_ascii_case("env") || name.eq_ignore_ascii_case("config")
            }) =>
        {
            // config() without arguments returns the repository
            matches!(call.args.as_deref().and_then(|args| args.first()), Some(Node::Argument(argument))
                if argument.expr.is_some())
        }
        Node::ExprStaticCall(call)
            if identifier_name(call.call.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("get")) =>
        {
            call.class.as_ref().and_then(resolved_name).is_some_and(|name| {
                let name = name.trim_start_matches('\\');
                name.eq_ignore_ascii_case("Config") || name.eq_ignore_ascii_case("Illuminate\\Support\\Facades\\Config")
            })
        }
        _ => types.get(value).is_some_and(|known| known.is_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn in_method(params: &str, body: &str) -> String {
        format!("<?php\nuse Carbon\\CarbonInterface;\nclass A {{ function run({params}) {{ {body} }} }}\n")
    }

    fn check(params: &str, body: &str, expected: &str) {
        assert_rule(
            &AddUnitStringArgToInt::default(),
            &in_method(params, body),
            &in_method(params, expected),
        );
    }

    #[test]
    fn casts_settings() {
        check(
            "CarbonInterface $date",
            r"$date->addMinutes(config('session.lifetime')); $date->addDay(env('TRIAL_DAYS', 5)); $date->addMonthsNoOverflow(\Illuminate\Support\Facades\Config::get('app.months'));",
            r"$date->addMinutes((int) config('session.lifetime')); $date->addDay((int) env('TRIAL_DAYS', 5)); $date->addMonthsNoOverflow((int) \Illuminate\Support\Facades\Config::get('app.months'));",
        );
    }

    #[test]
    fn casts_a_native_string() {
        check(
            "CarbonInterface $date, string $hours",
            "return $date->addHours($hours);",
            "return $date->addHours((int) $hours);",
        );
    }

    #[test]
    fn brackets_a_concat() {
        check(
            "CarbonInterface $date, string $hours",
            "return $date->addHours($hours . '0');",
            "return $date->addHours((int) ($hours . '0'));",
        );
    }

    #[test]
    fn keeps_other_values_and_methods() {
        for (params, body) in [
            ("CarbonInterface $date, string $value", "$date->subDays($value);"),
            ("CarbonInterface $date, string $value", "$date->addQuarters($value);"),
            ("CarbonInterface $date, int $hours", "$date->addHours($hours);"),
            ("CarbonInterface $date, float $days", "$date->addDays($days);"),
            ("CarbonInterface $date, $unknown", "$date->addWeeks($unknown);"),
            (
                "CarbonInterface $date",
                "$date->addMinutes((int) config('session.lifetime'));",
            ),
            ("CarbonInterface $date", "$date->addMinutes(config());"),
            ("CarbonInterface $date", "$date->addMinutes(config(...));"),
            ("$date, string $value", "$date->addDays($value);"),
        ] {
            check(params, body, body);
        }
    }

    #[test]
    fn reads_unit_methods() {
        for name in [
            "addDay",
            "addweekdays",
            "addYearsNoOverflow",
            "addMonthWithNoOverflow",
            "addMonthsWithoutOverflow",
        ] {
            assert!(is_add_unit(name), "{name}");
        }
        for name in ["add", "addDayss", "addQuarter", "addMonthsOverflow", "subDay"] {
            assert!(!is_add_unit(name), "{name}");
        }
    }
}
