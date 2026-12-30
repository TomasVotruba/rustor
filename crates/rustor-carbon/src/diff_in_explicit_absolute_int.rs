//! Makes the absolute int result of the Carbon 2 `diffIn*()` methods explicit, as Carbon 3 returns a signed float -
//! port of Rector's DiffInExplicitAbsoluteIntRector.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Arena, Argument, ExprMethodCall, ExprVariable, IntoNode, Node, Vec};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::positional_arguments;
use rustor_base::rule::internal::carbontype::is_carbon;
use rustor_base::rule::internal::cast::cast_int;
use rustor_base::rule::internal::nodeutil::{identifier_name, node_id};
use rustor_base::rule::internal::nodewalk::{inspect, replace, set_leading_trivia};
use rustor_base::rule::internal::snippet::parse_expression;
use rustor_base::rule::internal::{precedence, scope, tokens};

/// Return a signed float in Carbon 3
const FLOAT_METHOD_NAMES: &[&str] = &[
    "diffInYears",
    "diffInQuarters",
    "diffInMonths",
    "diffInWeeks",
    "diffInDays",
    "diffInHours",
    "diffInMinutes",
    "diffInSeconds",
    "diffInMilliseconds",
    "diffInMicroseconds",
];

/// Return a signed int in Carbon 3
const INT_METHOD_NAMES: &[&str] = &["diffInWeekdays", "diffInWeekendDays"];

/// Turns `$start->diffInDays($end)` into `(int) $start->diffInDays($end, true)`.
#[derive(Default)]
pub struct DiffInExplicitAbsoluteInt {
    class_registry: Option<Arc<Registry>>,
}

impl DiffInExplicitAbsoluteInt {
    /// Also reads the classes and types other files declare.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        DiffInExplicitAbsoluteInt {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for DiffInExplicitAbsoluteInt {
    fn name(&self) -> &'static str {
        "diff-in-explicit-absolute-int"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["diffin"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changes: HashMap<usize, Change> = HashMap::new();
        {
            let tree = &*root;
            let types = context.object_types(tree, self.class_registry.as_deref());
            let placed = placed_calls(tree);
            scope::walk(tree, &mut |node, scope| {
                if let Node::ExprMethodCall(call) = node
                    && let Some(name) = identifier_name(call.method.as_ref())
                    && (is_one_of(name, FLOAT_METHOD_NAMES) || is_one_of(name, INT_METHOD_NAMES))
                    // the 2nd argument is $absolute, once passed the result is explicit
                    && positional_arguments(call.args.as_deref().unwrap_or_default()).is_some_and(|args| args.len() < 2)
                    && call.var.as_ref().is_some_and(|var| is_carbon(&types, var, scope))
                {
                    let change = if is_one_of(name, INT_METHOD_NAMES) {
                        Change::Argument
                    } else {
                        placed.get(&node_id(node)).copied().unwrap_or(Change::Cast)
                    };
                    changes.insert(node_id(node), change);
                }
            });
        }
        if changes.is_empty() {
            return false;
        }

        let arena = context.arena;
        replace(root, &mut |node| {
            let change = changes.remove(&node_id(node))?;
            if let Node::ExprMethodCall(call) = node {
                add_absolute(arena, call);
            }
            if matches!(change, Change::Argument) {
                return None;
            }
            let cast = cast_int(arena, std::mem::replace(node, ExprVariable::default().node(arena)));
            Some(match change {
                Change::BracketedCast => precedence::wrap(arena, cast),
                _ => cast,
            })
        });
        true
    }
}

/// What a call needs besides the absolute argument.
#[derive(Clone, Copy)]
enum Change {
    /// Nothing, it is cast already, returns an int or sits in a string, with no place for a cast.
    Argument,
    Cast,
    BracketedCast,
}

/// The changes of the calls sitting where a plain cast does not fit, by node id.
fn placed_calls(root: &Node<'_>) -> HashMap<usize, Change> {
    let mut placed = HashMap::new();
    inspect(root, &mut |node| {
        let (mut expr, change) = match node {
            Node::ExprCastInt(cast) => (cast.expr.as_ref(), Change::Argument),
            Node::ScalarEncapsedStringBrackets(part) => (part.var.as_ref(), Change::Argument),
            // `**` binds tighter than a cast
            Node::ExprBinaryPow(pow) => (pow.left.as_ref(), Change::BracketedCast),
            _ => return true,
        };
        if matches!(change, Change::Argument) {
            while let Some(Node::ExprBrackets(brackets)) = expr {
                expr = brackets.expr.as_ref();
            }
        }
        if let Some(expr) = expr {
            placed.insert(node_id(expr), change);
        }
        true
    });
    placed
}

fn is_one_of(name: &str, names: &[&str]) -> bool {
    names.iter().any(|known| known.eq_ignore_ascii_case(name))
}

/// Passes `true` as the 2nd argument, after a `null` when there is no 1st one.
fn add_absolute<'a>(arena: &'a Arena, call: &mut ExprMethodCall<'a>) {
    let args = call.args.get_or_insert_with(|| Vec::new_in(arena));
    let separators = call.separator_tkns.get_or_insert_with(|| Vec::new_in(arena));
    let added: &[&str] = if args.is_empty() { &["null", "true"] } else { &["true"] };
    for value in added {
        let Some(mut expr) = parse_expression(arena, value) else {
            return;
        };
        if !args.is_empty() {
            set_leading_trivia(arena, &mut expr, tokens::whitespace(arena, " "));
            // a trailing comma separates already
            if separators.len() < args.len() {
                separators.push(tokens::char_token(arena, b','));
            }
        }
        args.push(
            Argument {
                expr: Some(expr),
                ..Default::default()
            }
            .node(arena),
        );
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
            &DiffInExplicitAbsoluteInt::default(),
            &in_method(params, body),
            &in_method(params, expected),
        );
    }

    const DATES: &str = "CarbonInterface $start, CarbonInterface $end";

    #[test]
    fn casts_a_float_result() {
        check(
            DATES,
            "$days = $start->diffInDays($end); return $start->diffInMonths();",
            "$days = (int) $start->diffInDays($end, true); return (int) $start->diffInMonths(null, true);",
        );
    }

    #[test]
    fn keeps_an_int_result_uncast() {
        check(
            DATES,
            "return $start->diffInWeekdays($end) + $start->diffInWeekendDays($end);",
            "return $start->diffInWeekdays($end, true) + $start->diffInWeekendDays($end, true);",
        );
    }

    #[test]
    fn keeps_one_cast() {
        check(
            DATES,
            "return (int) $start->diffInHours($end) + (int) ($start->diffInHours($end));",
            "return (int) $start->diffInHours($end, true) + (int) ($start->diffInHours($end, true));",
        );
    }

    #[test]
    fn adds_only_the_argument_in_a_string() {
        check(
            DATES,
            r#"return "{$start->diffInDays($end)} days";"#,
            r#"return "{$start->diffInDays($end, true)} days";"#,
        );
    }

    #[test]
    fn brackets_the_base_of_a_power() {
        check(
            DATES,
            "return $start->diffInDays($end) ** 2;",
            "return ((int) $start->diffInDays($end, true)) ** 2;",
        );
    }

    #[test]
    fn changes_a_nested_call() {
        check(
            DATES,
            "return $start->diffInDays($end->addDays($start->diffInDays($end)));",
            "return (int) $start->diffInDays($end->addDays((int) $start->diffInDays($end, true)), true);",
        );
    }

    #[test]
    fn follows_a_trailing_comma() {
        check(
            DATES,
            "return $start->diffInDays(\n$end,\n);",
            "return (int) $start->diffInDays(\n$end, true\n);",
        );
    }

    #[test]
    fn keeps_explicit_and_unclear_calls() {
        for (params, body) in [
            (
                DATES,
                "$start->diffInDays($end, false); $start->diffInDays($end, true);",
            ),
            (
                DATES,
                "$start->diffInDays(absolute: false); $start->diffInDays(...$args); $start->diffInDays(...);",
            ),
            (
                "?CarbonInterface $start, CarbonInterface $end",
                "$start?->diffInDays($end); $start->diffInDays($end);",
            ),
            (
                "\\DateTimeInterface $start, $end",
                "$end->diffInDays($start); $start->diffInDays($end);",
            ),
        ] {
            check(params, body, body);
        }
    }
}
