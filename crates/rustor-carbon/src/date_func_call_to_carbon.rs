//! Replaces `date()` and `strtotime()` calls and `time() - <seconds>` with Carbon calls - port of Rector's
//! DateFuncCallToCarbonRector:
//!
//! - `date('Y-m-d')` becomes `\Carbon\Carbon::now()->format('Y-m-d')`
//! - `date($format, strtotime($date))` becomes `\Carbon\Carbon::parse($date)->format($format)`
//! - `date($format, $timestamp)` becomes `\Carbon\Carbon::createFromTimestamp($timestamp)->format($format)`
//! - `strtotime($date)` becomes `\Carbon\Carbon::parse($date)->getTimestamp()`
//! - `time() - 60 * 2` becomes `\Carbon\Carbon::now()->subMinutes(2)->getTimestamp()`
//!
//! Like Rector, the second `date()` argument must be proven an integer - an integer literal, `time()`, a
//! Carbon `getTimestamp()` call, a variable holding one of those, a parameter natively typed `int` and
//! never rebound, or a property typed `int`, by its `@var` too.

use std::collections::HashSet;

use php_parser::ast::{Arena, ExprBinaryMinus, ExprFunctionCall, Node};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::arraydoc;
use rustor_base::rule::internal::carboncall;
use rustor_base::rule::internal::flow::Type;
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::literalvariable;
use rustor_base::rule::internal::methodreturn;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk;

/// Tried in order, the first that divides the seconds wins.
const TIME_UNITS: [(&str, i64); 5] = [
    ("Weeks", 604_800),
    ("Days", 86_400),
    ("Hours", 3_600),
    ("Minutes", 60),
    ("Seconds", 1),
];

/// Migrates date function calls to Carbon.
#[derive(Default)]
pub struct DateFuncCallToCarbon;

impl Rule for DateFuncCallToCarbon {
    fn name(&self) -> &'static str {
        "date-func-call-to-carbon"
    }

    /// The timestamp rewrites run first, so a variable they turn into a Carbon timestamp then proves a
    /// `date()` argument an integer.
    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let documented_dates = documented_int_dates(root, context);
        let mut changed = false;
        nodewalk::replace(root, &mut |node| {
            let replacement = rewrite_call(arena, node);
            changed |= replacement.is_some();
            replacement
        });

        let mut timestamp_dates = timestamp_dates(root);
        timestamp_dates.extend(documented_dates);
        if timestamp_dates.is_empty() {
            return changed;
        }
        nodewalk::replace(root, &mut |node| {
            let Node::ExprFunctionCall(call) = node else {
                return None;
            };
            if !timestamp_dates.contains(&address(call)) {
                return None;
            }
            let trivia = nodewalk::leading_token(node).and_then(|leading| leading.free_floating);
            let Node::ExprFunctionCall(call) = node else {
                return None;
            };
            let [format_expr, timestamp] = <[Node<'a>; 2]>::try_from(funccall::take_argument_expressions(call)).ok()?;
            let created = carboncall::static_call_with_trivia(
                arena,
                carboncall::CARBON,
                "createFromTimestamp",
                trivia,
                vec![timestamp],
            );
            Some(format(arena, created, format_expr))
        });
        true
    }
}

fn address(call: &ExprFunctionCall<'_>) -> usize {
    std::ptr::from_ref(call) as usize
}

/// The first pass: `time() - <seconds>`, `date('...')`, `date($format, strtotime($date))` and
/// `strtotime($date)`.
fn rewrite_call<'a>(arena: &'a Arena, node: &mut Node<'a>) -> Option<Node<'a>> {
    let trivia = nodewalk::leading_token(node).and_then(|leading| leading.free_floating);
    if let Node::ExprBinaryMinus(minus) = node {
        return subtracted_time(arena, minus, trivia);
    }
    if funccall::named(node, "date", 1).is_some() {
        let Node::ExprFunctionCall(call) = node else {
            return None;
        };
        if !matches!(argument_expr(call, 0), Some(Node::ScalarString(_))) {
            return None;
        }
        let [format_expr] = <[Node<'a>; 1]>::try_from(funccall::take_argument_expressions(call)).ok()?;
        let now = carboncall::static_call_with_trivia(arena, carboncall::CARBON, "now", trivia, Vec::new());
        return Some(format(arena, now, format_expr));
    }
    if funccall::named(node, "date", 2).is_some() {
        let Node::ExprFunctionCall(call) = node else {
            return None;
        };
        funccall::named(argument_expr(call, 1)?, "strtotime", 1)?;
        let [format_expr, timestamp] = <[Node<'a>; 2]>::try_from(funccall::take_argument_expressions(call)).ok()?;
        let Node::ExprFunctionCall(timestamp) = timestamp else {
            return None;
        };
        let date = funccall::take_argument_expressions(timestamp);
        let parse = carboncall::static_call_with_trivia(arena, carboncall::CARBON, "parse", trivia, date);
        return Some(format(arena, parse, format_expr));
    }
    if funccall::named(node, "strtotime", 1).is_some() {
        let Node::ExprFunctionCall(call) = node else {
            return None;
        };
        let date = funccall::take_argument_expressions(call);
        let parse = carboncall::static_call_with_trivia(arena, carboncall::CARBON, "parse", trivia, date);
        return Some(carboncall::method_call(arena, parse, "getTimestamp", Vec::new()));
    }
    None
}

/// The `date()` calls whose second argument is a property fetch typed int, by its `@var` too, as Rector reads it.
fn documented_int_dates(root: &Node<'_>, context: &FileContext<'_>) -> HashSet<usize> {
    let mut types = None;
    let mut dates = HashSet::new();
    nodewalk::inspect(root, &mut |node| {
        if let Some(call) = funccall::named(node, "date", 2)
            && let Some(timestamp) = argument_expr(call, 1)
            && matches!(timestamp, Node::ExprPropertyFetch(_) | Node::ExprStaticPropertyFetch(_))
            && types
                .get_or_insert_with(|| context.file_types_alone(root))
                .documented(timestamp)
                .is_some_and(Type::is_int)
        {
            dates.insert(address(call));
        }
        true
    });
    dates
}

/// The `date()` calls whose second argument is proven an integer timestamp.
fn timestamp_dates(root: &Node<'_>) -> HashSet<usize> {
    let held_timestamps: HashSet<usize> = literalvariable::arguments(root, "date", 2, 1, &is_timestamp)
        .into_keys()
        .collect();
    let int_params = int_param_reads(root);
    let mut dates = HashSet::new();
    nodewalk::inspect(root, &mut |node| {
        if let Some(call) = funccall::named(node, "date", 2)
            && let Some(timestamp) = argument_expr(call, 1)
        {
            let proven = is_timestamp(timestamp)
                || matches!(timestamp, Node::ExprVariable(variable) if {
                    let key = literalvariable::address(variable);
                    held_timestamps.contains(&key) || int_params.contains(&key)
                });
            if proven {
                dates.insert(address(call));
            }
        }
        true
    });
    dates
}

/// The reads, by address, of parameters natively typed `int` that their function never rebinds.
fn int_param_reads(root: &Node<'_>) -> HashSet<usize> {
    let mut reads = HashSet::new();
    nodewalk::inspect(root, &mut |node| {
        let (params, written_body, body) = match node {
            Node::StmtClassMethod(method) => match method.stmt.as_ref() {
                Some(stmt) => (method.params.as_deref(), stmt, std::slice::from_ref(stmt)),
                None => return true,
            },
            Node::StmtFunction(function) => (
                function.params.as_deref(),
                node,
                function.stmts.as_deref().unwrap_or_default(),
            ),
            Node::ExprClosure(closure) => (
                closure.params.as_deref(),
                node,
                closure.stmts.as_deref().unwrap_or_default(),
            ),
            _ => return true,
        };
        for (name, type_name) in methodreturn::scalar_parameter_types(params) {
            if type_name != "int" || methodreturn::is_written_besides_increment(written_body, &name) {
                continue;
            }
            arraydoc::scoped_inspect(body, &mut |child| {
                if let Node::ExprVariable(variable) = child
                    && arraydoc::variable_name(Some(child)) == name
                {
                    reads.insert(literalvariable::address(variable));
                }
                true
            });
        }
        true
    });
    reads
}

fn argument_expr<'t, 'a>(call: &'t ExprFunctionCall<'a>, index: usize) -> Option<&'t Node<'a>> {
    match call.args.as_deref()?.get(index)? {
        Node::Argument(argument) => argument.expr.as_ref(),
        _ => None,
    }
}

fn format<'a>(arena: &'a Arena, carbon_call: Node<'a>, format_expr: Node<'a>) -> Node<'a> {
    carboncall::method_call(arena, carbon_call, "format", vec![format_expr])
}

/// Turns `time() - <seconds>` into a Carbon subtraction in the largest unit that divides the seconds.
fn subtracted_time<'a>(
    arena: &'a Arena,
    minus: &ExprBinaryMinus<'a>,
    trivia: rustor_base::rule::internal::tokens::Trivia<'a>,
) -> Option<Node<'a>> {
    funccall::named(minus.left.as_ref()?, "time", 0)?;
    let seconds = product(minus.right.as_ref()?)?;
    let (unit, size) = TIME_UNITS.iter().find(|(_, size)| seconds % size == 0)?;
    let now = carboncall::static_call_with_trivia(arena, carboncall::CARBON, "now", trivia, Vec::new());
    let subtracted = carboncall::method_call(
        arena,
        now,
        &format!("sub{unit}"),
        vec![carboncall::int(arena, seconds / size)],
    );
    Some(carboncall::method_call(arena, subtracted, "getTimestamp", Vec::new()))
}

/// Evaluates an integer literal or a product of them, brackets allowed.
fn product(expr: &Node<'_>) -> Option<i64> {
    match expr {
        Node::ExprBrackets(brackets) => product(brackets.expr.as_ref()?),
        Node::ScalarLnumber(_) => decimal(expr),
        Node::ExprBinaryMul(mul) => {
            let left = product(mul.left.as_ref()?)?;
            let right = product(mul.right.as_ref()?)?;
            if left != 0 && right > (1_i64 << 62) / left {
                return None;
            }
            Some(left * right)
        }
        _ => None,
    }
}

/// Reads a plain decimal literal; hex, octal, binary and separated spellings are left to a human.
fn decimal(expr: &Node<'_>) -> Option<i64> {
    let Node::ScalarLnumber(literal) = expr else {
        return None;
    };
    let digits = text(literal.value);
    if digits.len() > 1 && digits.starts_with('0') {
        return None;
    }
    if !digits.bytes().all(|digit| digit.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// Whether the expression is proven to be an integer timestamp: an integer literal, `time()`, or
/// `getTimestamp()` on a Carbon factory chain.
fn is_timestamp(expr: &Node<'_>) -> bool {
    match expr {
        Node::ScalarLnumber(_) => decimal(expr).is_some(),
        Node::ExprFunctionCall(_) => funccall::named(expr, "time", 0).is_some(),
        Node::ExprMethodCall(call) => {
            identifier_name(call.method.as_ref()) == Some("getTimestamp")
                && call.args.as_deref().unwrap_or_default().is_empty()
                && call.var.as_ref().is_some_and(is_carbon_chain)
        }
        _ => false,
    }
}

/// Whether the expression is a method chain rooted in a static call on Carbon.
fn is_carbon_chain(expr: &Node<'_>) -> bool {
    match expr {
        Node::ExprMethodCall(call) => call.var.as_ref().is_some_and(is_carbon_chain),
        Node::ExprStaticCall(call) => {
            let Some(Node::NameFullyQualified(name)) = call.class.as_ref() else {
                return false;
            };
            let mut segments = std::vec::Vec::new();
            for part in name.parts.iter().flatten() {
                let Node::NamePart(part) = part else {
                    return false;
                };
                segments.push(text(part.value));
            }
            segments.join("\\") == carboncall::CARBON
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&DateFuncCallToCarbon, source, expected);
    }

    #[test]
    fn formats_now_for_a_lone_format() {
        check(
            "<?php class SomeClass { public function run() { $date = date('Y-m-d'); } }",
            r"<?php class SomeClass { public function run() { $date = \Carbon\Carbon::now()->format('Y-m-d'); } }",
        );
    }

    #[test]
    fn parses_the_strtotime_argument_of_date() {
        check(
            "<?php $formatted = date('d.m.Y', strtotime('2025-02-21'));",
            r"<?php $formatted = \Carbon\Carbon::parse('2025-02-21')->format('d.m.Y');",
        );
    }

    #[test]
    fn turns_strtotime_into_a_parsed_timestamp() {
        check(
            "<?php $timestamp = strtotime('2025-02-20');",
            r"<?php $timestamp = \Carbon\Carbon::parse('2025-02-20')->getTimestamp();",
        );
    }

    #[test]
    fn keeps_a_strtotime_with_a_base_timestamp_converting_the_base() {
        check(
            "<?php $timestamp = strtotime('+1 day', strtotime('1:00 am'));",
            r"<?php $timestamp = strtotime('+1 day', \Carbon\Carbon::parse('1:00 am')->getTimestamp());",
        );
    }

    #[test]
    fn creates_from_a_timestamp_variable_assigned_by_time() {
        check(
            "<?php class SomeClass { public function run() { $var = time(); $formatted = date('d.m.Y', $var); } }",
            r"<?php class SomeClass { public function run() { $var = time(); $formatted = \Carbon\Carbon::createFromTimestamp($var)->format('d.m.Y'); } }",
        );
    }

    #[test]
    fn creates_from_a_timestamp_variable_assigned_by_strtotime() {
        check(
            "<?php class SomeClass { public function run() { $var = strtotime('2025-02-21'); $formatted = date('d.m.Y', $var); } }",
            r"<?php class SomeClass { public function run() { $var = \Carbon\Carbon::parse('2025-02-21')->getTimestamp(); $formatted = \Carbon\Carbon::createFromTimestamp($var)->format('d.m.Y'); } }",
        );
    }

    #[test]
    fn creates_from_an_integer_literal() {
        check(
            "<?php $formatted = date($format, 86400);",
            r"<?php $formatted = \Carbon\Carbon::createFromTimestamp(86400)->format($format);",
        );
    }

    #[test]
    fn creates_from_a_native_int_parameter() {
        check(
            "<?php function run(int $timestamp) { return date('Y', $timestamp); }",
            r"<?php function run(int $timestamp) { return \Carbon\Carbon::createFromTimestamp($timestamp)->format('Y'); }",
        );
    }

    #[test]
    fn keeps_a_rebound_int_parameter() {
        let source = "<?php function run(int $timestamp) { $timestamp = $value; return date('Y', $timestamp); }";
        check(source, source);
    }

    #[test]
    fn keeps_a_nullable_int_parameter() {
        let source = "<?php function run(?int $timestamp) { return date('Y', $timestamp); }";
        check(source, source);
    }

    #[test]
    fn subtracts_in_the_largest_dividing_unit() {
        check(
            "<?php $a = time() - 2; $b = time() - (60 * 2); $c = time() - (60 * 60 * 24 * 14);",
            r"<?php $a = \Carbon\Carbon::now()->subSeconds(2)->getTimestamp(); $b = \Carbon\Carbon::now()->subMinutes(2)->getTimestamp(); $c = \Carbon\Carbon::now()->subWeeks(2)->getTimestamp();",
        );
    }

    #[test]
    fn keeps_a_subtraction_with_a_variable_factor() {
        let source = "<?php $ago = time() - 60 * $minutes;";
        check(source, source);
    }

    #[test]
    fn keeps_a_timestamp_not_proven_an_integer() {
        let source = "<?php function run($timestamp) { return date('Y', $timestamp); }";
        check(source, source);
    }

    #[test]
    fn keeps_a_lone_non_literal_format() {
        let source = "<?php $date = date($format);";
        check(source, source);
    }

    #[test]
    fn keeps_first_class_callables() {
        let source = "<?php $date = date(...); $ago = time(...) - 2;";
        check(source, source);
    }

    #[test]
    fn formats_a_property_documented_as_an_int() {
        check(
            "<?php class SomeClass { /** @var int */ private $time = 0; /** @var string */ private $day = ''; public function run() { return [date('Y', $this->time), date('Y', $this->day)]; } }",
            r"<?php class SomeClass { /** @var int */ private $time = 0; /** @var string */ private $day = ''; public function run() { return [\Carbon\Carbon::createFromTimestamp($this->time)->format('Y'), date('Y', $this->day)]; } }",
        );
    }
}
