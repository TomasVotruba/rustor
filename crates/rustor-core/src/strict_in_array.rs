//! Passes `true` as the third argument of `in_array()` when the needle and every haystack value share a
//! scalar type, so the strict search finds exactly what the loose one did.
//!
//! The needle must be a parameter of the enclosing function declared with scalar types only and never rebound
//! or passed on, or any expression the flow pass proves an int, a float or a string. A string is matched only
//! against non-numeric ones, as `'1' == '01'` and `'1e1' == '10'`. The haystack must be an array literal of scalar literals - written
//! inline or held by a variable assigned it once. A parameter typed with a known enum takes a haystack of
//! its cases, as `==` compares enum cases by identity.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{ExprFunctionCall, Node};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::enumcollector::EnumCollector;
use rustor_base::rule::internal::flow::{Atom, TypeMap};
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::{funccall, literalvariable, methodreturn, variablescope};

use crate::use_identical_over_equal_with_same_type::is_non_numeric_string;

/// Replaces `in_array($value, ['a', 'b'])` with `in_array($value, ['a', 'b'], true)` for a `string $value`.
#[derive(Default)]
pub struct StrictInArray {
    signatures: Option<Arc<Collector>>,
    enums: Option<Arc<EnumCollector>>,
}

impl StrictInArray {
    pub fn new(signatures: Arc<Collector>, enums: Arc<EnumCollector>) -> Self {
        StrictInArray {
            signatures: Some(signatures),
            enums: Some(enums),
        }
    }
}

impl Rule for StrictInArray {
    fn name(&self) -> &'static str {
        "strict-in-array"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut strict: HashSet<usize> = HashSet::new();
        {
            let tree = &*root;
            let held_arrays =
                literalvariable::arguments(tree, "in_array", 2, 1, &|literal| value_types(literal).is_some());
            let types = context.types(tree, self.signatures.as_deref());
            let enums = self.enums.as_deref();
            inspect(tree, &mut |node| {
                if let Some(call) = funccall::named(node, "in_array", 2)
                    && has_proven_needle(call, &held_arrays, &types)
                {
                    strict.insert(address(call));
                }
                match node {
                    Node::StmtFunction(function) => {
                        let body: Vec<_> = function.stmts.iter().flatten().collect();
                        stricten_calls(function.params.as_deref(), &body, &held_arrays, enums, &mut strict);
                    }
                    Node::StmtClassMethod(method) => {
                        if let Some(Node::StmtStmtList(list)) = &method.stmt {
                            let body: Vec<_> = list.stmts.iter().flatten().collect();
                            stricten_calls(method.params.as_deref(), &body, &held_arrays, enums, &mut strict);
                        }
                    }
                    Node::ExprClosure(closure) => {
                        let body: Vec<_> = closure.stmts.iter().flatten().collect();
                        stricten_calls(closure.params.as_deref(), &body, &held_arrays, enums, &mut strict);
                    }
                    Node::ExprArrowFunction(function) => {
                        let body: Vec<_> = function.expr.iter().collect();
                        stricten_calls(function.params.as_deref(), &body, &held_arrays, enums, &mut strict);
                    }
                    _ => {}
                }
                true
            });
        }
        if strict.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            if let Node::ExprFunctionCall(call) = node
                && strict.contains(&address(call))
            {
                funccall::append_true(arena, call);
            }
            true
        });
        true
    }
}

fn address(call: &ExprFunctionCall<'_>) -> usize {
    std::ptr::from_ref(call) as usize
}

/// Whether the flow pass types the needle as the haystack values, with no numeric string among them.
fn has_proven_needle<'t, 'a>(
    call: &'t ExprFunctionCall<'a>,
    held_arrays: &HashMap<usize, &'t Node<'a>>,
    types: &TypeMap,
) -> bool {
    let arguments = call.args.as_deref().unwrap_or_default();
    let (Some(needle), Some(haystack)) = (argument(arguments, 0), argument(arguments, 1)) else {
        return false;
    };
    // Rector keeps a needle of one known value
    if literal_type(needle).is_some() {
        return false;
    }
    let expected = match types.get_defined(needle).map(|known| known.atoms()) {
        Some([Atom::Int]) => "int",
        Some([Atom::Float]) => "float",
        Some([Atom::String]) => "string",
        _ => return false,
    };
    let Node::ExprArray(array) = held(haystack, held_arrays) else {
        return false;
    };
    array.items.iter().flatten().all(|item| {
        let Node::ExprArrayItem(item) = item else {
            return false;
        };
        item.ellipsis_tkn.is_none()
            && item.ampersand_tkn.is_none()
            && item.val.as_ref().is_some_and(|value| {
                literal_type(value) == Some(expected) && (expected != "string" || is_non_numeric_string(value))
            })
    })
}

/// The array literal a variable holds, or the haystack itself.
fn held<'t, 'a>(haystack: &'t Node<'a>, held_arrays: &HashMap<usize, &'t Node<'a>>) -> &'t Node<'a> {
    match haystack {
        Node::ExprVariable(variable) => held_arrays
            .get(&literalvariable::address(variable))
            .copied()
            .unwrap_or(haystack),
        _ => haystack,
    }
}

/// Picks the in_array() calls of one function body to make strict, leaving nested functions to their own
/// pass.
fn stricten_calls<'t, 'a>(
    params: Option<&[Node<'a>]>,
    body: &[&'t Node<'a>],
    held_arrays: &HashMap<usize, &'t Node<'a>>,
    enums: Option<&EnumCollector>,
    strict: &mut HashSet<usize>,
) {
    if body.iter().any(|statement| variablescope::has_hidden_access(statement)) {
        return;
    }
    let parameter_types = scalar_parameter_types(params.unwrap_or_default());
    let enum_types = enums
        .map(|enums| enum_parameter_types(params.unwrap_or_default(), enums))
        .unwrap_or_default();
    if parameter_types.is_empty() && enum_types.is_empty() {
        return;
    }

    let mut calls = Vec::new();
    let mut passed_on: HashSet<&'a str> = HashSet::new();
    for &statement in body {
        inspect(statement, &mut |node| {
            if matches!(
                node,
                Node::StmtFunction(_) | Node::StmtClass(_) | Node::ExprClosure(_) | Node::ExprArrowFunction(_)
            ) {
                return false;
            }
            if let Some(call) = funccall::named(node, "in_array", 2) {
                calls.push(call);
                return true;
            }
            // a by-reference argument may rebind the variable to another type
            passed_on.extend(argument_variables(node));
            true
        });
    }

    for call in calls {
        let arguments = call.args.as_deref().unwrap_or_default();
        let Some(Node::ExprVariable(needle)) = argument(arguments, 0) else {
            continue;
        };
        let Some(name) = identifier_name(needle.name.as_ref()) else {
            continue;
        };
        if passed_on.contains(name) {
            continue;
        }
        if !parameter_types.contains_key(name) && !enum_types.contains_key(name) {
            continue;
        }
        if body.iter().any(|statement| methodreturn::is_written(statement, name)) {
            continue;
        }
        let Some(haystack) = argument(arguments, 1) else {
            continue;
        };
        let haystack = held(haystack, held_arrays);
        if let (Some(enum_name), Some(enums)) = (enum_types.get(name), enums) {
            if are_cases_of(haystack, enum_name, enums) {
                strict.insert(address(call));
            }
            continue;
        }
        let Some(accepted) = parameter_types.get(name) else {
            continue;
        };
        let Some(values) = value_types(haystack) else {
            continue;
        };
        // == compares numeric strings as numbers, e.g. '1e1' == '10'
        if has_numeric_string(haystack) {
            continue;
        }
        if values.iter().all(|value| accepted.contains(*value)) {
            strict.insert(address(call));
        }
    }
}

fn argument<'t, 'a>(arguments: &'t [Node<'a>], index: usize) -> Option<&'t Node<'a>> {
    match arguments.get(index)? {
        Node::Argument(argument) => argument.expr.as_ref(),
        _ => None,
    }
}

/// Names the plain variables a call passes as arguments.
fn argument_variables<'a>(node: &Node<'a>) -> Vec<&'a str> {
    let arguments = match node {
        Node::ExprFunctionCall(call) => call.args.as_deref(),
        Node::ExprMethodCall(call) => call.args.as_deref(),
        Node::ExprNullsafeMethodCall(call) => call.args.as_deref(),
        Node::ExprStaticCall(call) => call.args.as_deref(),
        Node::ExprNew(call) => call.args.as_deref(),
        _ => None,
    };
    arguments
        .unwrap_or_default()
        .iter()
        .filter_map(|argument| match argument {
            Node::Argument(argument) => match &argument.expr {
                Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// Maps each parameter declared with scalar types only to the set of those types.
fn scalar_parameter_types<'a>(params: &[Node<'a>]) -> HashMap<&'a str, HashSet<String>> {
    let mut types = HashMap::new();
    for param in params {
        let Node::Parameter(param) = param else {
            continue;
        };
        if param.ampersand_tkn.is_some() || param.variadic_tkn.is_some() {
            continue;
        }
        let Some(Node::ExprVariable(variable)) = &param.var else {
            continue;
        };
        let Some(name) = identifier_name(variable.name.as_ref()) else {
            continue;
        };
        let Some(mut accepted) = declared_types(param.r#type.as_ref()) else {
            continue;
        };
        if param
            .default_value
            .as_ref()
            .is_some_and(|default| funccall::is_constant(default, "null"))
        {
            accepted.insert("null".to_string());
        }
        types.insert(name, accepted);
    }
    types
}

/// Maps each parameter declared with a known enum, and nothing else, to the enum name.
fn enum_parameter_types<'a>(params: &[Node<'a>], enums: &EnumCollector) -> HashMap<&'a str, String> {
    let mut types = HashMap::new();
    for param in params {
        let Node::Parameter(param) = param else {
            continue;
        };
        if param.ampersand_tkn.is_some() || param.variadic_tkn.is_some() || param.default_value.is_some() {
            continue;
        }
        let (Some(Node::ExprVariable(variable)), Some(type_node @ Node::Name(_))) = (&param.var, &param.r#type) else {
            continue;
        };
        let (Some(name), Some(enum_name)) = (identifier_name(variable.name.as_ref()), resolved_name(type_node)) else {
            continue;
        };
        if enums.scalar_type(enum_name).is_some() {
            types.insert(name, enum_name.to_string());
        }
    }
    types
}

/// Whether the haystack is an array literal of `Enum::CASE` fetches of the enum only.
fn are_cases_of(haystack: &Node<'_>, enum_name: &str, enums: &EnumCollector) -> bool {
    let Node::ExprArray(array) = haystack else {
        return false;
    };
    let mut items = array.items.iter().flatten().peekable();
    items.peek().is_some()
        && items.all(|item| {
            let Node::ExprArrayItem(item) = item else {
                return false;
            };
            let Some(Node::ExprClassConstFetch(fetch)) = &item.val else {
                return false;
            };
            item.ellipsis_tkn.is_none()
                && item.ampersand_tkn.is_none()
                && fetch.class.as_ref().and_then(resolved_name).is_some_and(|class| {
                    class
                        .strip_prefix('\\')
                        .unwrap_or(class)
                        .eq_ignore_ascii_case(enum_name.strip_prefix('\\').unwrap_or(enum_name))
                })
                && identifier_name(fetch.r#const.as_ref()).is_some_and(|case| enums.has_case(enum_name, case))
        })
}

/// Reads a scalar type declaration - single, nullable or a union.
fn declared_types(type_node: Option<&Node<'_>>) -> Option<HashSet<String>> {
    let mut accepted = HashSet::new();
    let members: Vec<&Node<'_>> = match type_node? {
        Node::Nullable(nullable) => {
            accepted.insert("null".to_string());
            nullable.expr.iter().collect()
        }
        Node::Union(union) => union.types.iter().flatten().collect(),
        node => vec![node],
    };
    for member in members {
        let type_name = scalar_type_name(member)?;
        if type_name == "bool" {
            accepted.insert("true".to_string());
            accepted.insert("false".to_string());
        }
        accepted.insert(type_name);
    }
    Some(accepted)
}

fn scalar_type_name(type_node: &Node<'_>) -> Option<String> {
    let type_name = match type_node {
        Node::Identifier(identifier) => text(identifier.value),
        Node::Name(_) => text(funccall::single_name_part(Some(type_node))?.value),
        _ => return None,
    }
    .to_lowercase();
    matches!(
        type_name.as_str(),
        "int" | "float" | "string" | "bool" | "true" | "false" | "null"
    )
    .then_some(type_name)
}

/// Lists the type of every value of an array literal made of scalar literals only.
fn value_types(expr: &Node<'_>) -> Option<Vec<&'static str>> {
    let Node::ExprArray(array) = expr else {
        return None;
    };
    let mut types = Vec::new();
    for item in array.items.iter().flatten() {
        let Node::ExprArrayItem(item) = item else {
            return None;
        };
        let Some(value) = &item.val else {
            continue;
        };
        if item.ellipsis_tkn.is_some() || item.ampersand_tkn.is_some() {
            return None;
        }
        types.push(literal_type(value)?);
    }
    Some(types)
}

/// Whether an array literal holds a string value that may read as a number.
fn has_numeric_string(expr: &Node<'_>) -> bool {
    let Node::ExprArray(array) = expr else {
        return false;
    };
    array.items.iter().flatten().any(|item| {
        let Node::ExprArrayItem(item) = item else {
            return false;
        };
        item.val
            .as_ref()
            .is_some_and(|value| literal_type(value) == Some("string") && !is_non_numeric_string(value))
    })
}

fn literal_type(expr: &Node<'_>) -> Option<&'static str> {
    match expr {
        Node::ExprUnaryMinus(minus) => match &minus.expr {
            Some(inner @ (Node::ScalarLnumber(_) | Node::ScalarDnumber(_))) => literal_type(inner),
            _ => None,
        },
        // an int literal past the int range is a float
        Node::ScalarLnumber(number) => fits_int(&text(number.value).replace('_', "")).then_some("int"),
        Node::ScalarDnumber(_) => Some("float"),
        Node::ScalarString(_) | Node::ScalarEncapsed(_) | Node::ScalarHeredoc(_) => Some("string"),
        Node::ExprConstFetch(_) => ["true", "false", "null"]
            .into_iter()
            .find(|constant| funccall::is_constant(expr, constant)),
        _ => None,
    }
}

/// Whether an integer literal, read with its base prefix, fits a 64-bit int.
fn fits_int(literal: &str) -> bool {
    let lower = literal.to_ascii_lowercase();
    let (digits, radix) = if let Some(rest) = lower.strip_prefix("0x") {
        (rest, 16)
    } else if let Some(rest) = lower.strip_prefix("0b") {
        (rest, 2)
    } else if let Some(rest) = lower.strip_prefix("0o") {
        (rest, 8)
    } else if lower.len() > 1
        && let Some(rest) = lower.strip_prefix('0')
    {
        (rest, 8)
    } else {
        (lower.as_str(), 10)
    };
    !digits.is_empty() && i64::from_str_radix(digits, radix).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{assert_rule, with_root};

    fn check(source: &str, expected: &str) {
        assert_rule(&StrictInArray::default(), source, expected);
    }

    fn check_with_enums(source: &str, expected: &str) {
        let mut enums = EnumCollector::new();
        with_root(source, |_, root| enums.collect(root));
        let rule = StrictInArray::new(Arc::new(Collector::new()), Arc::new(enums));
        assert_rule(&rule, source, expected);
    }

    #[test]
    fn adds_true_for_an_enum_parameter_and_its_cases() {
        check_with_enums(
            "<?php\nenum Status { case Active; case Inactive; }\nfunction run(Status $status) { return in_array($status, [Status::Active, Status::Inactive]); }",
            "<?php\nenum Status { case Active; case Inactive; }\nfunction run(Status $status) { return in_array($status, [Status::Active, Status::Inactive], true); }",
        );
    }

    #[test]
    fn keeps_an_enum_parameter_against_a_constant() {
        let source = "<?php\nenum Status { case Active; const DEFAULT = 'a'; }\nfunction run(Status $status) { return in_array($status, [Status::Active, Status::DEFAULT]); }";
        check_with_enums(source, source);
    }

    #[test]
    fn keeps_a_class_parameter_against_its_constants() {
        let source = "<?php\nclass Status { const Active = 1; }\nfunction run(Status $status) { return in_array($status, [Status::Active]); }";
        check_with_enums(source, source);
    }

    #[test]
    fn adds_true_for_a_string_parameter_and_string_values() {
        check(
            "<?php\nfunction run(string $value) { return in_array($value, ['one', 'two']); }",
            "<?php\nfunction run(string $value) { return in_array($value, ['one', 'two'], true); }",
        );
    }

    #[test]
    fn adds_true_for_an_int_parameter_and_int_values() {
        check(
            "<?php\nfunction run(int $value) { return in_array($value, [1, -2, 3]); }",
            "<?php\nfunction run(int $value) { return in_array($value, [1, -2, 3], true); }",
        );
    }

    #[test]
    fn adds_true_for_a_nullable_union_parameter() {
        check(
            "<?php\nfunction run(int|string|null $value) { return in_array($value, [1, 'a', null]); }",
            "<?php\nfunction run(int|string|null $value) { return in_array($value, [1, 'a', null], true); }",
        );
    }

    #[test]
    fn adds_true_for_a_haystack_held_by_a_variable() {
        check(
            "<?php\nfunction run(string $value) {\n    $items = ['a', 'b'];\n    return in_array($value, $items);\n}",
            "<?php\nfunction run(string $value) {\n    $items = ['a', 'b'];\n    return in_array($value, $items, true);\n}",
        );
    }

    #[test]
    fn adds_true_in_an_arrow_function() {
        check(
            "<?php\n$check = fn (string $value) => in_array($value, ['a']);",
            "<?php\n$check = fn (string $value) => in_array($value, ['a'], true);",
        );
    }

    #[test]
    fn keeps_an_int_parameter_against_string_values() {
        check(
            "<?php\nfunction run(int $value) { return in_array($value, ['10', '20']); }",
            "<?php\nfunction run(int $value) { return in_array($value, ['10', '20']); }",
        );
    }

    #[test]
    fn keeps_a_string_parameter_against_numeric_string_values() {
        let source = "<?php\nfunction run(string $code) { return in_array($code, ['10', '20']); }";
        check(source, source);
    }

    #[test]
    fn keeps_a_union_parameter_against_a_numeric_string_value() {
        let source = "<?php\nfunction run(int|string $value) { return in_array($value, [1, '10']); }";
        check(source, source);
    }

    #[test]
    fn keeps_a_float_parameter_against_int_values() {
        check(
            "<?php\nfunction run(float $value) { return in_array($value, [1, 2]); }",
            "<?php\nfunction run(float $value) { return in_array($value, [1, 2]); }",
        );
    }

    #[test]
    fn keeps_a_mixed_parameter() {
        check(
            "<?php\nfunction run(mixed $value) { return in_array($value, ['a']); }",
            "<?php\nfunction run(mixed $value) { return in_array($value, ['a']); }",
        );
    }

    #[test]
    fn keeps_an_untyped_parameter() {
        check(
            "<?php\nfunction run($value) { return in_array($value, ['a']); }",
            "<?php\nfunction run($value) { return in_array($value, ['a']); }",
        );
    }

    #[test]
    fn keeps_a_literal_needle() {
        check(
            "<?php\nreturn in_array(10, [10, 20]);",
            "<?php\nreturn in_array(10, [10, 20]);",
        );
    }

    #[test]
    fn keeps_a_reassigned_parameter() {
        check(
            "<?php\nfunction run(string $value) { $value = 5; return in_array($value, ['a']); }",
            "<?php\nfunction run(string $value) { $value = 5; return in_array($value, ['a']); }",
        );
    }

    #[test]
    fn keeps_a_parameter_passed_to_another_call() {
        check(
            "<?php\nfunction run(string $value) { settype($value, 'int'); return in_array($value, ['a']); }",
            "<?php\nfunction run(string $value) { settype($value, 'int'); return in_array($value, ['a']); }",
        );
    }

    #[test]
    fn keeps_a_haystack_with_a_non_literal_value() {
        check(
            "<?php\nfunction run(string $value) { return in_array($value, ['a', $other]); }",
            "<?php\nfunction run(string $value) { return in_array($value, ['a', $other]); }",
        );
    }

    #[test]
    fn keeps_a_parameter_array_haystack() {
        check(
            "<?php\nfunction run(string $value, array $items) { return in_array($value, $items); }",
            "<?php\nfunction run(string $value, array $items) { return in_array($value, $items); }",
        );
    }

    #[test]
    fn adds_true_for_an_outer_parameter_read_in_a_closure() {
        check(
            "<?php\nfunction run(string $value) { return function () use ($value) { return in_array($value, ['a']); }; }",
            "<?php\nfunction run(string $value) { return function () use ($value) { return in_array($value, ['a'], true); }; }",
        );
    }

    #[test]
    fn adds_true_for_a_call_returning_a_string() {
        check(
            "<?php\nfunction run($value) { return in_array(strtolower($value), ['min', 'max']); }",
            "<?php\nfunction run($value) { return in_array(strtolower($value), ['min', 'max'], true); }",
        );
    }

    #[test]
    fn keeps_a_call_returning_a_string_against_a_numeric_string() {
        let source = "<?php\nfunction run($value) { return in_array(trim($value), ['1', 'yes']); }";
        check(source, source);
    }

    #[test]
    fn keeps_a_local_some_path_leaves_undefined() {
        let source =
            "<?php\nfunction run($flag) { if ($flag) { $value = trim($flag); } return in_array($value, ['']); }";
        check(source, source);
    }
}
