//! Folds `max($lower, min($upper, $value))` and `min($upper, max($lower,
//! $value))` into `clamp($value, $lower, $upper)`, the function PHP 8.6 adds.
//! Both bounds must be literals, or variables assigned a literal once, known
//! not to cross, since `clamp()` throws where `min()`/`max()` would not.

use std::collections::HashMap;

use php_parser::ast::{Arena, Argument, ExprFunctionCall, IntoNode, Node, ScalarString, Vec};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{
    comment_text, inspect, leading_token, replace, set_leading_trivia, token_comments,
};
use rustor_base::rule::internal::{funccall, tokens, variablescope};

/// The largest integer a float holds exactly.
const LARGEST_EXACT_INTEGER: i64 = 1 << 53;

/// Replaces a `min()`/`max()` pair bounding a value with `clamp()`.
#[derive(Default)]
pub struct MinMaxToClamp {
    pub php_version: Option<Version>,
}

impl MinMaxToClamp {
    pub fn new(php_version: Option<Version>) -> Self {
        MinMaxToClamp { php_version }
    }
}

impl Rule for MinMaxToClamp {
    fn name(&self) -> &'static str {
        "min-max-to-clamp"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["max"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 6)))
        {
            return false;
        }
        let known = known_variables(root);
        let mut changed = false;
        replace(root, &mut |node| {
            changed |= as_clamp(context.arena, node, &known);
            None
        });
        changed
    }
}

/// A bound as far as comparing it goes: a non-numeric string, or a number
/// that is exact unless it stands for `PHP_INT_MAX`.
#[derive(Clone, Debug, Default)]
struct Bound {
    is_string: bool,
    number: f64,
    exact: bool,
    text: String,
}

/// Whether lower is certainly not above upper.
fn not_above(lower: &Bound, upper: &Bound) -> bool {
    if lower.is_string || upper.is_string {
        return lower.is_string && upper.is_string && lower.text <= upper.text;
    }
    if lower.number < upper.number {
        return true;
    }
    lower.number == upper.number && lower.exact && upper.exact
}

/// Reads a bound: a literal, `PHP_INT_MIN`/`PHP_INT_MAX`, or a variable known
/// to hold a literal.
fn read_bound(expr: &Node<'_>, known: Option<&HashMap<usize, Bound>>) -> Option<Bound> {
    match expr {
        Node::ExprVariable(_) => known?.get(&address(expr)).cloned(),
        Node::ExprConstFetch(fetch) => {
            let part = funccall::single_name_part(fetch.r#const.as_ref())?;
            match text(part.value) {
                "PHP_INT_MIN" => Some(Bound {
                    number: i64::MIN as f64,
                    exact: true,
                    ..Default::default()
                }),
                "PHP_INT_MAX" => Some(Bound {
                    number: i64::MAX as f64,
                    ..Default::default()
                }),
                _ => None,
            }
        }
        Node::ScalarString(literal) => Some(Bound {
            is_string: true,
            text: non_numeric_string(literal)?,
            ..Default::default()
        }),
        _ => Some(Bound {
            number: numeric_literal(expr)?,
            exact: true,
            ..Default::default()
        }),
    }
}

/// The text of a plain string literal that cannot read as a number.
fn non_numeric_string(literal: &ScalarString<'_>) -> Option<String> {
    if literal.minus_tkn.is_some() {
        return None;
    }
    let raw = text(literal.value);
    let bytes = raw.as_bytes();
    if bytes.len() < 3 || bytes[0] != bytes[bytes.len() - 1] || (bytes[0] != b'\'' && bytes[0] != b'"') {
        return None;
    }
    let inner = &raw[1..raw.len() - 1];
    if inner.contains(['\\', '$']) || " \t\n\r\x0b\x0c+-.0123456789".contains(inner.chars().next()?) {
        return None;
    }
    Some(inner.to_string())
}

/// The value of a number literal, negated or not.
fn numeric_literal(expr: &Node<'_>) -> Option<f64> {
    let (sign, expr) = match expr {
        Node::ExprUnaryMinus(minus) => (-1.0, minus.expr.as_ref()?),
        _ => (1.0, expr),
    };
    match expr {
        Node::ScalarLnumber(literal) => {
            let integer = parse_int(&text(literal.value).replace('_', ""))?;
            (integer <= LARGEST_EXACT_INTEGER).then_some(sign * integer as f64)
        }
        Node::ScalarDnumber(literal) => {
            let number: f64 = text(literal.value).replace('_', "").parse().ok()?;
            number.is_finite().then_some(sign * number)
        }
        _ => None,
    }
}

/// Parses an integer literal the way Go's `strconv.ParseInt(s, 0, 64)` does:
/// a `0x`, `0b`, `0o` or `0` prefix picks the base.
fn parse_int(literal: &str) -> Option<i64> {
    let lower = literal.to_ascii_lowercase();
    let (radix, rest) = if let Some(rest) = lower.strip_prefix("0x") {
        (16, rest)
    } else if let Some(rest) = lower.strip_prefix("0b") {
        (2, rest)
    } else if let Some(rest) = lower.strip_prefix("0o") {
        (8, rest)
    } else if lower.len() > 1 && lower.starts_with('0') {
        (8, &lower[1..])
    } else {
        (10, lower.as_str())
    };
    if rest.is_empty() || !rest.chars().all(|character| character.is_digit(radix)) {
        return None;
    }
    i64::from_str_radix(rest, radix).ok()
}

/// Rewrites a `max(min())` or `min(max())` call in place into `clamp()`, telling whether it touched the call.
fn as_clamp<'a>(arena: &'a Arena, node: &mut Node<'a>, known: &HashMap<usize, Bound>) -> bool {
    let (inner_name, outer_is_lower) = if funccall::named(node, "max", 2).is_some() {
        ("min", true)
    } else if funccall::named(node, "min", 2).is_some() {
        ("max", false)
    } else {
        return false;
    };
    let Some((inner_index, value_index)) = clamp_plan(node, inner_name, outer_is_lower, known) else {
        return false;
    };
    let Node::ExprFunctionCall(outer) = node else {
        return false;
    };
    let mut outer_arguments = funccall::take_argument_expressions(outer);
    let outer_bound = outer_arguments.remove(1 - inner_index);
    let Some(Node::ExprFunctionCall(inner)) = outer_arguments.pop() else {
        return true;
    };
    let mut inner_arguments = funccall::take_argument_expressions(inner);
    let inner_bound = inner_arguments.remove(1 - value_index);
    let Some(mut value) = inner_arguments.pop() else {
        return true;
    };
    let (mut lower, mut upper) = if outer_is_lower {
        (outer_bound, inner_bound)
    } else {
        (inner_bound, outer_bound)
    };
    set_leading_trivia(arena, &mut value, None);
    set_leading_trivia(arena, &mut lower, tokens::whitespace(arena, " "));
    set_leading_trivia(arena, &mut upper, tokens::whitespace(arena, " "));

    let mut arguments = Vec::new_in(arena);
    for expr in [value, lower, upper] {
        arguments.push(
            Argument {
                expr: Some(expr),
                ..Default::default()
            }
            .node(arena),
        );
    }
    let mut separators = Vec::new_in(arena);
    separators.push(tokens::char_token(arena, b','));
    separators.push(tokens::char_token(arena, b','));
    outer.args = Some(arguments);
    outer.separator_tkns = Some(separators);
    funccall::rename(arena, outer, "clamp");
    true
}

/// Which outer argument holds the inner call and which inner argument the
/// clamped value, when the bounds are known and do not cross.
fn clamp_plan(
    node: &Node<'_>,
    inner_name: &str,
    outer_is_lower: bool,
    known: &HashMap<usize, Bound>,
) -> Option<(usize, usize)> {
    let Node::ExprFunctionCall(outer) = node else {
        return None;
    };
    if comment_text(node) != token_comments(leading_token(node)) || separator_carries_comment(outer) {
        return None;
    }
    let [first, second] = argument_expressions(outer)?;
    let (inner_index, inner_node, outer_bound) = if funccall::named(first, inner_name, 2).is_some() {
        (0, first, second)
    } else if funccall::named(second, inner_name, 2).is_some() {
        (1, second, first)
    } else {
        return None;
    };
    let outer_bound_value = read_bound(outer_bound, Some(known))?;
    let Node::ExprFunctionCall(inner) = inner_node else {
        return None;
    };
    if separator_carries_comment(inner) {
        return None;
    }
    let [inner_first, inner_second] = argument_expressions(inner)?;
    let (value_index, value, inner_bound_value) = match read_bound(inner_second, Some(known)) {
        Some(bound) => (0, inner_first, bound),
        None => (1, inner_second, read_bound(inner_first, Some(known))?),
    };
    if read_bound(value, Some(known)).is_some() {
        return None;
    }
    let (lower, upper) = if outer_is_lower {
        (&outer_bound_value, &inner_bound_value)
    } else {
        (&inner_bound_value, &outer_bound_value)
    };
    not_above(lower, upper).then_some((inner_index, value_index))
}

fn argument_expressions<'t, 'a>(call: &'t ExprFunctionCall<'a>) -> Option<[&'t Node<'a>; 2]> {
    let [Node::Argument(first), Node::Argument(second)] = call.args.as_deref()? else {
        return None;
    };
    Some([first.expr.as_ref()?, second.expr.as_ref()?])
}

fn separator_carries_comment(call: &ExprFunctionCall<'_>) -> bool {
    call.separator_tkns
        .iter()
        .flatten()
        .any(|separator| !token_comments(Some(separator)).is_empty())
}

/// Maps each `min()`/`max()` argument variable that reads a literal assigned
/// once in the same scope to that literal's bound.
fn known_variables(root: &Node<'_>) -> HashMap<usize, Bound> {
    let mut known = HashMap::new();
    inspect(root, &mut |node| {
        match node {
            Node::Root(file) => {
                let mut statements = std::vec::Vec::new();
                for statement in file.stmts.iter().flatten() {
                    match statement {
                        Node::StmtNamespace(namespace) if namespace.stmts.is_some() => {
                            statements.extend(namespace.stmts.iter().flatten());
                        }
                        _ => statements.push(statement),
                    }
                }
                collect_known_variables(node, &statements, &mut known);
            }
            Node::StmtFunction(function) => {
                let statements: std::vec::Vec<&Node<'_>> = function.stmts.iter().flatten().collect();
                collect_known_variables(node, &statements, &mut known);
            }
            Node::StmtClassMethod(method) => {
                if let Some(Node::StmtStmtList(list)) = &method.stmt {
                    let statements: std::vec::Vec<&Node<'_>> = list.stmts.iter().flatten().collect();
                    collect_known_variables(node, &statements, &mut known);
                }
            }
            Node::ExprClosure(closure) => {
                let statements: std::vec::Vec<&Node<'_>> = closure.stmts.iter().flatten().collect();
                collect_known_variables(node, &statements, &mut known);
            }
            _ => {}
        }
        true
    });
    known
}

fn collect_known_variables(scope: &Node<'_>, statements: &[&Node<'_>], known: &mut HashMap<usize, Bound>) {
    if variablescope::has_hidden_access(scope) || has_goto(scope) {
        return;
    }
    let mut literals: HashMap<&str, Option<Bound>> = HashMap::new();
    let mut assigned_at: HashMap<&str, usize> = HashMap::new();
    for (index, statement) in statements.iter().enumerate() {
        let Some((name, bound)) = literal_assignment(statement) else {
            continue;
        };
        if let Some(previous) = literals.get_mut(name) {
            *previous = None;
            continue;
        }
        literals.insert(name, Some(bound));
        assigned_at.insert(name, index);
    }

    let mut reads: HashMap<&str, std::vec::Vec<usize>> = HashMap::new();
    for (index, statement) in statements.iter().enumerate() {
        inspect(statement, &mut |node| {
            if matches!(
                node,
                Node::ExprClosure(_)
                    | Node::StmtFunction(_)
                    | Node::StmtClass(_)
                    | Node::StmtInterface(_)
                    | Node::StmtTrait(_)
                    | Node::StmtEnum(_)
            ) {
                return false;
            }
            for argument in min_max_arguments(node) {
                let Node::ExprVariable(variable) = argument else {
                    continue;
                };
                let Some(name) = identifier_name(variable.name.as_ref()) else {
                    continue;
                };
                if !literals.get(name).is_some_and(Option::is_some)
                    || assigned_at.get(name).is_some_and(|&at| index <= at)
                {
                    continue;
                }
                reads.entry(name).or_default().push(address(argument));
            }
            true
        });
    }

    for (name, literal) in &literals {
        let Some(bound) = literal else {
            continue;
        };
        let name_reads = reads.get(name).map(std::vec::Vec::as_slice).unwrap_or_default();
        if variablescope::count_variable(scope, name) != 1 + name_reads.len() {
            continue;
        }
        for &variable in name_reads {
            known.insert(variable, bound.clone());
        }
    }
}

/// The variable name and literal bound of a `$name = <literal>;` statement.
fn literal_assignment<'a>(statement: &Node<'a>) -> Option<(&'a str, Bound)> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let Some(Node::ExprAssign(assign)) = &expression.expr else {
        return None;
    };
    let Some(Node::ExprVariable(variable)) = &assign.var else {
        return None;
    };
    let name = identifier_name(variable.name.as_ref())?;
    Some((name, read_bound(assign.expr.as_ref()?, None)?))
}

fn min_max_arguments<'t, 'a>(node: &'t Node<'a>) -> std::vec::Vec<&'t Node<'a>> {
    let Some(call) = funccall::named(node, "min", 2).or_else(|| funccall::named(node, "max", 2)) else {
        return std::vec::Vec::new();
    };
    argument_expressions(call).map(std::vec::Vec::from).unwrap_or_default()
}

fn has_goto(scope: &Node<'_>) -> bool {
    let mut found = false;
    inspect(scope, &mut |node| {
        if matches!(node, Node::StmtGoto(_) | Node::StmtLabel(_)) {
            found = true;
        }
        !found
    });
    found
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&MinMaxToClamp::default(), source, expected);
    }

    fn unchanged(source: &str) {
        check(source, source);
    }

    #[test]
    fn folds_max_over_min() {
        check(
            "<?php $x = max(0, min(100, $value));",
            "<?php $x = clamp($value, 0, 100);",
        );
    }

    #[test]
    fn folds_max_over_min_with_the_value_first() {
        check(
            "<?php $x = max(0, min($value, 100));",
            "<?php $x = clamp($value, 0, 100);",
        );
    }

    #[test]
    fn folds_max_with_the_inner_call_first() {
        check(
            "<?php $x = max(min($value, 100), 0);",
            "<?php $x = clamp($value, 0, 100);",
        );
    }

    #[test]
    fn folds_max_with_the_inner_call_first_and_the_value_last() {
        check(
            "<?php $x = max(min(100, $value), 0);",
            "<?php $x = clamp($value, 0, 100);",
        );
    }

    #[test]
    fn folds_min_over_max() {
        check(
            "<?php $x = min(100, max(0, $value));",
            "<?php $x = clamp($value, 0, 100);",
        );
    }

    #[test]
    fn folds_min_over_max_with_the_value_first() {
        check(
            "<?php $x = min(100, max($value, 0));",
            "<?php $x = clamp($value, 0, 100);",
        );
    }

    #[test]
    fn folds_min_with_the_inner_call_first() {
        check(
            "<?php $x = min(max($value, 0), 100);",
            "<?php $x = clamp($value, 0, 100);",
        );
    }

    #[test]
    fn folds_min_with_the_inner_call_first_and_the_value_last() {
        check(
            "<?php $x = min(max(0, $value), 100);",
            "<?php $x = clamp($value, 0, 100);",
        );
    }

    #[test]
    fn folds_negative_and_float_bounds() {
        check(
            "<?php $x = max(-1.5, min(2.5, $this->ratio()));",
            "<?php $x = clamp($this->ratio(), -1.5, 2.5);",
        );
    }

    #[test]
    fn folds_equal_bounds() {
        check("<?php $x = max(5, min(5, $value));", "<?php $x = clamp($value, 5, 5);");
    }

    #[test]
    fn folds_a_root_qualified_call() {
        check(
            "<?php $x = \\max(0, \\min(100, $value));",
            "<?php $x = \\clamp($value, 0, 100);",
        );
    }

    #[test]
    fn keeps_a_comment_in_front_of_the_call() {
        check(
            "<?php\n// pin it\nmax(0, min(100, $value));",
            "<?php\n// pin it\nclamp($value, 0, 100);",
        );
    }

    #[test]
    fn leaves_a_lower_bound_above_the_upper_bound_untouched() {
        unchanged("<?php $x = max(10, min(5, $value));");
    }

    #[test]
    fn leaves_a_variable_outer_bound_untouched() {
        unchanged("<?php $x = max($min, min(100, $value));");
    }

    #[test]
    fn leaves_a_variable_inner_bound_untouched() {
        unchanged("<?php $x = max(0, min($limit, $value));");
    }

    #[test]
    fn folds_integer_limit_constant_bounds() {
        check(
            "<?php $x = max(PHP_INT_MIN, min(PHP_INT_MAX, $value));",
            "<?php $x = clamp($value, PHP_INT_MIN, PHP_INT_MAX);",
        );
    }

    #[test]
    fn folds_a_literal_below_php_int_max() {
        check(
            "<?php $x = min(PHP_INT_MAX, max(0, $value));",
            "<?php $x = clamp($value, 0, PHP_INT_MAX);",
        );
    }

    #[test]
    fn leaves_php_int_max_as_the_lower_bound_untouched() {
        unchanged("<?php $x = max(PHP_INT_MAX, min(PHP_INT_MIN, $value));");
    }

    #[test]
    fn leaves_an_unknown_constant_bound_untouched() {
        unchanged("<?php $x = max(0, min(LIMIT, $value));");
    }

    #[test]
    fn folds_ordered_string_bounds() {
        check(
            "<?php $x = max('a', min('z', $value));",
            "<?php $x = clamp($value, 'a', 'z');",
        );
    }

    #[test]
    fn leaves_reversed_string_bounds_untouched() {
        unchanged("<?php $x = max('z', min('a', $value));");
    }

    #[test]
    fn leaves_numeric_string_bounds_untouched() {
        unchanged("<?php $x = max('10', min('9', $value));");
    }

    #[test]
    fn leaves_a_string_against_a_number_untouched() {
        unchanged("<?php $x = max(0, min('z', $value));");
    }

    #[test]
    fn folds_a_variable_assigned_a_literal_once() {
        check(
            "<?php\n$limit = 100;\nfn (int $value) => max(0, min($limit, $value));",
            "<?php\n$limit = 100;\nfn (int $value) => clamp($value, 0, $limit);",
        );
    }

    #[test]
    fn folds_a_variable_assigned_a_literal_once_with_the_value_first() {
        check(
            "<?php\n$limit = 100;\nfn (int $value) => max(0, min($value, $limit));",
            "<?php\n$limit = 100;\nfn (int $value) => clamp($value, 0, $limit);",
        );
    }

    #[test]
    fn folds_a_variable_inside_a_function_body() {
        check(
            "<?php\nfunction pin($value) {\n    $limit = 100;\n    return max(0, min($limit, $value));\n}",
            "<?php\nfunction pin($value) {\n    $limit = 100;\n    return clamp($value, 0, $limit);\n}",
        );
    }

    #[test]
    fn leaves_a_reassigned_variable_untouched() {
        unchanged("<?php\n$limit = 100;\n$limit = -5;\nfn (int $value) => max(0, min($limit, $value));");
    }

    #[test]
    fn leaves_a_variable_with_a_compound_assign_untouched() {
        unchanged("<?php\n$limit = 100;\n$limit -= 200;\nfn (int $value) => max(0, min($limit, $value));");
    }

    #[test]
    fn leaves_a_variable_passed_elsewhere_untouched() {
        unchanged("<?php\n$limit = 100;\nchange($limit);\nfn (int $value) => max(0, min($limit, $value));");
    }

    #[test]
    fn leaves_a_variable_taken_by_reference_untouched() {
        unchanged("<?php\n$limit = 100;\n$alias = &$limit;\nfn (int $value) => max(0, min($limit, $value));");
    }

    #[test]
    fn leaves_a_variable_assigned_inside_a_branch_untouched() {
        unchanged("<?php\nif ($flag) {\n    $limit = 100;\n}\nfn (int $value) => max(0, min($limit, $value));");
    }

    #[test]
    fn leaves_a_variable_read_before_its_assignment_untouched() {
        unchanged("<?php\n$pin = fn (int $value) => max(0, min($limit, $value));\n$limit = 100;");
    }

    #[test]
    fn leaves_a_variable_read_inside_a_closure_untouched() {
        unchanged("<?php\n$limit = 100;\nfunction () use ($value) { return max(0, min($limit, $value)); };");
    }

    #[test]
    fn leaves_a_variable_shadowed_by_an_arrow_function_parameter_untouched() {
        unchanged("<?php\n$limit = 100;\nfn (int $value, int $limit) => max(0, min($limit, $value));");
    }

    #[test]
    fn leaves_a_variable_below_the_lower_bound_untouched() {
        unchanged("<?php\n$limit = -1;\nfn (int $value) => max(0, min($limit, $value));");
    }

    #[test]
    fn leaves_the_same_function_nested_untouched() {
        unchanged("<?php $x = max($min, max($max, $value));");
    }

    #[test]
    fn leaves_two_literals_inside_untouched() {
        unchanged("<?php $x = max(0, min(100, 50));");
    }

    #[test]
    fn leaves_a_three_argument_call_untouched() {
        unchanged("<?php $x = max(0, min(100, $value, $other));");
    }

    #[test]
    fn leaves_a_spread_argument_untouched() {
        unchanged("<?php $x = max(0, min(...$values));");
    }

    #[test]
    fn leaves_a_call_carrying_an_inner_comment_untouched() {
        unchanged("<?php $x = max(0, min(100, /* cap */ $value));");
    }

    #[test]
    fn leaves_a_call_commented_before_a_comma_untouched() {
        unchanged("<?php $x = max(0, min(100 /* cap */, $value));");
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php $x = max(0, min(100, $value));";
        assert_rule(&MinMaxToClamp::new(Some(Version::new(8, 5))), source, source);
    }
}
