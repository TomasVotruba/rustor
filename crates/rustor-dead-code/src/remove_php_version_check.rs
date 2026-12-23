//! Removes or unwraps an `if` that compares the running PHP version against
//! one the target's minimum version already decides: `PHP_VERSION_ID`,
//! `PHP_MAJOR_VERSION` or `version_compare(PHP_VERSION, ...)` set against a
//! literal. Only the minimum is known, so a condition is decided only when it
//! holds, or fails, for every version from the minimum up. An `if` with an
//! empty body and no other branch goes whatever its outcome, as its condition
//! does nothing.

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall::{is_constant as is_constant_any_case, named, single_name_part};
use rustor_base::rule::internal::ifunwrap::{self, Branch};
use rustor_base::rule::internal::nodeutil::text;

/// Removes PHP version checks the target version decides.
#[derive(Default)]
pub struct RemovePhpVersionCheck {
    php_version: Option<Version>,
}

impl RemovePhpVersionCheck {
    pub fn with_version(php_version: Option<Version>) -> Self {
        RemovePhpVersionCheck { php_version }
    }
}

impl Rule for RemovePhpVersionCheck {
    fn name(&self) -> &'static str {
        "remove-php-version-check"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["php_version", "php_major_version"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let Some(minimum) = &self.php_version else {
            return false;
        };
        let mut changed = false;
        ifunwrap::rewrite(context.arena, root, &mut |if_node| {
            let Some((outcome, true)) = if_node.cond.as_ref().map(|cond| evaluate(cond, minimum)) else {
                return Branch::Keep;
            };
            let branch = match outcome {
                Outcome::Always => Branch::Body,
                Outcome::Never => Branch::Else,
                Outcome::Undecided
                    if is_empty_block(if_node.stmt.as_ref())
                        && if_node.else_if.as_ref().is_none_or(|else_if| else_if.is_empty())
                        && if_node.r#else.is_none() =>
                {
                    Branch::Else
                }
                Outcome::Undecided => Branch::Keep,
            };
            changed |= branch != Branch::Keep;
            branch
        });
        changed
    }
}

/// What a condition evaluates to across every version from the target's
/// minimum up.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Undecided,
    Always,
    Never,
}

impl Outcome {
    fn negate(self) -> Self {
        match self {
            Outcome::Always => Outcome::Never,
            Outcome::Never => Outcome::Always,
            Outcome::Undecided => Outcome::Undecided,
        }
    }
}

/// The sign comparisons of the running version against a literal can take.
type Signs<'r> = Box<dyn Fn(i64) -> Vec<i64> + 'r>;

/// Decides a condition, and reports whether it is a version check at all,
/// decided or not.
fn evaluate(condition: &Node<'_>, minimum: &Version) -> (Outcome, bool) {
    match condition {
        Node::ExprBrackets(expr) => {
            return expr
                .expr
                .as_ref()
                .map_or((Outcome::Undecided, false), |inner| evaluate(inner, minimum));
        }
        Node::ExprBooleanNot(expr) => {
            let (value, recognized) = expr
                .expr
                .as_ref()
                .map_or((Outcome::Undecided, false), |inner| evaluate(inner, minimum));
            return (value.negate(), recognized);
        }
        Node::ExprFunctionCall(_) => return evaluate_version_compare(condition, minimum),
        _ => {}
    }

    let Some((operator, Some(left), Some(right))) = comparison(condition) else {
        return (Outcome::Undecided, false);
    };
    if let Some(value) = evaluate_boolean_comparison(operator, left, right, minimum) {
        return (value, true);
    }
    if let Some(value) = evaluate_boolean_comparison(mirror(operator), right, left, minimum) {
        return (value, true);
    }
    if let Some(signs) = running_against(left, minimum)
        && let Some(number) = int_literal(right)
    {
        return (decide_signs(&signs(number), operator), true);
    }
    if let Some(signs) = running_against(right, minimum)
        && let Some(number) = int_literal(left)
    {
        return (decide_signs(&signs(number), mirror(operator)), true);
    }
    (Outcome::Undecided, false)
}

/// Decides `versionCheck == 1`, `versionCheck !== true` and the like, where
/// the left operand is a version check yielding a bool.
fn evaluate_boolean_comparison(
    operator: &str,
    left: &Node<'_>,
    right: &Node<'_>,
    minimum: &Version,
) -> Option<Outcome> {
    let Node::ExprFunctionCall(call) = left else {
        return None;
    };
    if call.args.as_ref().is_none_or(|args| args.len() != 3) {
        return None;
    }
    let (mut value, true) = evaluate_version_compare(left, minimum) else {
        return None;
    };
    let mut truthy = if is_constant_any_case(right, "true") {
        true
    } else if is_constant_any_case(right, "false") {
        false
    } else {
        let number = int_literal(right)?;
        if (number != 0 && number != 1) || operator == "===" || operator == "!==" {
            return None;
        }
        number == 1
    };
    match operator {
        "==" | "===" => {}
        "!=" | "!==" => truthy = !truthy,
        _ => return None,
    }
    if !truthy {
        value = value.negate();
    }
    Some(value)
}

/// Decides a three-argument `version_compare()` of `PHP_VERSION` against a
/// literal version.
fn evaluate_version_compare(node: &Node<'_>, minimum: &Version) -> (Outcome, bool) {
    let Some(call) = named(node, "version_compare", 3) else {
        return (Outcome::Undecided, false);
    };
    let arguments = call.args.as_deref().unwrap_or_default();
    let Some(signs) = version_compare_signs(arguments, minimum) else {
        return (Outcome::Undecided, false);
    };
    let Some(operator) = argument_expr(arguments, 2).and_then(string_literal) else {
        return (Outcome::Undecided, false);
    };
    let operator = match operator {
        "<" | "lt" => "<",
        "<=" | "le" => "<=",
        ">" | "gt" => ">",
        ">=" | "ge" => ">=",
        "==" | "eq" => "==",
        "!=" | "<>" | "ne" => "!=",
        _ => return (Outcome::Undecided, false),
    };
    (decide_signs(&signs, operator), true)
}

/// The signs a comparison of the running version against a literal can take,
/// for `PHP_VERSION_ID`, `PHP_MAJOR_VERSION` and a two-argument
/// `version_compare()`, whose result is that sign.
fn running_against<'r>(expr: &Node<'_>, minimum: &'r Version) -> Option<Signs<'r>> {
    if is_constant(expr, "PHP_VERSION_ID") {
        let minimum_id = (minimum.major * 10000 + minimum.minor * 100) as i64;
        return Some(Box::new(move |literal| signs_from(minimum_id, literal)));
    }
    if is_constant(expr, "PHP_MAJOR_VERSION") {
        return Some(Box::new(move |literal| signs_from(minimum.major as i64, literal)));
    }
    let call = named(expr, "version_compare", 2)?;
    let signs = version_compare_signs(call.args.as_deref().unwrap_or_default(), minimum)?;
    // version_compare() yields the sign itself, so compare that to the literal
    Some(Box::new(move |literal| {
        signs.iter().map(|&sign| compare_int(sign, literal)).collect()
    }))
}

/// The signs `version_compare(a, b)` can take, with `PHP_VERSION` on one side
/// and a literal version on the other.
fn version_compare_signs(arguments: &[Node<'_>], minimum: &Version) -> Option<Vec<i64>> {
    let first = argument_expr(arguments, 0)?;
    let second = argument_expr(arguments, 1)?;
    let minimum_parts = [minimum.major as i64, minimum.minor as i64, 0];
    if is_constant(first, "PHP_VERSION") {
        let parts = version_literal(second)?;
        return Some(running_signs(&minimum_parts, &parts));
    }
    if is_constant(second, "PHP_VERSION") {
        let parts = version_literal(first)?;
        return Some(
            running_signs(&minimum_parts, &parts)
                .into_iter()
                .map(|sign| -sign)
                .collect(),
        );
    }
    None
}

/// The signs comparing a running version, at least the minimum, against a
/// literal can take.
fn running_signs(minimum: &[i64], literal: &[i64]) -> Vec<i64> {
    match compare_versions(minimum, literal) {
        1 => vec![1],
        0 => vec![0, 1],
        _ => vec![-1, 0, 1],
    }
}

/// The signs comparing a running number, at least the minimum, against a
/// literal can take.
fn signs_from(minimum: i64, literal: i64) -> Vec<i64> {
    running_signs(&[minimum], &[literal])
}

fn decide_signs(signs: &[i64], operator: &str) -> Outcome {
    let (mut holds, mut fails) = (false, false);
    for &sign in signs {
        let Some(result) = sign_holds(sign, operator) else {
            return Outcome::Undecided;
        };
        if result {
            holds = true;
        } else {
            fails = true;
        }
    }
    match (holds, fails) {
        (true, false) => Outcome::Always,
        (false, true) => Outcome::Never,
        _ => Outcome::Undecided,
    }
}

/// Whether `a <operator> b` holds when comparing a to b gives sign.
fn sign_holds(sign: i64, operator: &str) -> Option<bool> {
    Some(match operator {
        "<" => sign < 0,
        "<=" => sign <= 0,
        ">" => sign > 0,
        ">=" => sign >= 0,
        "==" | "===" => sign == 0,
        "!=" | "!==" => sign != 0,
        _ => return None,
    })
}

/// Splits a binary comparison into its operator and operands.
fn comparison<'t, 'a>(condition: &'t Node<'a>) -> Option<(&'static str, Option<&'t Node<'a>>, Option<&'t Node<'a>>)> {
    Some(match condition {
        Node::ExprBinarySmaller(expr) => ("<", expr.left.as_ref(), expr.right.as_ref()),
        Node::ExprBinarySmallerOrEqual(expr) => ("<=", expr.left.as_ref(), expr.right.as_ref()),
        Node::ExprBinaryGreater(expr) => (">", expr.left.as_ref(), expr.right.as_ref()),
        Node::ExprBinaryGreaterOrEqual(expr) => (">=", expr.left.as_ref(), expr.right.as_ref()),
        Node::ExprBinaryEqual(expr) => ("==", expr.left.as_ref(), expr.right.as_ref()),
        Node::ExprBinaryNotEqual(expr) => ("!=", expr.left.as_ref(), expr.right.as_ref()),
        Node::ExprBinaryIdentical(expr) => ("===", expr.left.as_ref(), expr.right.as_ref()),
        Node::ExprBinaryNotIdentical(expr) => ("!==", expr.left.as_ref(), expr.right.as_ref()),
        _ => return None,
    })
}

/// The operator that compares the operands the other way round.
fn mirror(operator: &'static str) -> &'static str {
    match operator {
        "<" => ">",
        "<=" => ">=",
        ">" => "<",
        ">=" => "<=",
        _ => operator,
    }
}

fn compare_int(left: i64, right: i64) -> i64 {
    match left.cmp(&right) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Greater => 1,
        std::cmp::Ordering::Equal => 0,
    }
}

/// Compares dotted versions the way version_compare() does for plain
/// numbers: part by part, a longer version winning a tie.
fn compare_versions(left: &[i64], right: &[i64]) -> i64 {
    for (left_part, right_part) in left.iter().zip(right) {
        let sign = compare_int(*left_part, *right_part);
        if sign != 0 {
            return sign;
        }
    }
    compare_int(left.len() as i64, right.len() as i64)
}

/// Reads a literal version made of dot-separated numbers: a string, a float
/// or an int.
fn version_literal(expr: &Node<'_>) -> Option<Vec<i64>> {
    let version = match expr {
        Node::ScalarString(_) => string_literal(expr)?,
        Node::ScalarDnumber(literal) => {
            // PHP prints 7.10 as "7.1", so a trailing zero would misread the version
            let value = text(literal.value);
            if value.ends_with('0') {
                return None;
            }
            value
        }
        Node::ScalarLnumber(literal) => text(literal.value),
        _ => return None,
    };
    let pieces: Vec<&str> = version.split('.').collect();
    if pieces.len() > 3 {
        return None;
    }
    pieces
        .into_iter()
        .map(|piece| {
            if piece.is_empty() || !piece.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            piece.parse::<i64>().ok()
        })
        .collect()
}

/// The text of a quoted string free of escapes and interpolation.
fn string_literal<'a>(expr: &Node<'a>) -> Option<&'a str> {
    let Node::ScalarString(literal) = expr else {
        return None;
    };
    let value = text(literal.value);
    let bytes = value.as_bytes();
    if bytes.len() < 2 {
        return None;
    }
    let quote = bytes[0];
    if (quote != b'\'' && quote != b'"') || bytes[bytes.len() - 1] != quote {
        return None;
    }
    let inner = &value[1..value.len() - 1];
    if inner.contains(['\\', '$']) {
        return None;
    }
    Some(inner)
}

/// Reads a plain decimal int literal, optionally negated.
fn int_literal(expr: &Node<'_>) -> Option<i64> {
    if let Node::ExprUnaryMinus(minus) = expr {
        return int_literal(minus.expr.as_ref()?).map(|number| -number);
    }
    let Node::ScalarLnumber(literal) = expr else {
        return None;
    };
    let value = text(literal.value);
    if !value.bytes().all(|byte| byte.is_ascii_digit()) || (value.len() > 1 && value.starts_with('0')) {
        return None;
    }
    value.parse().ok()
}

/// Matches a global constant by its exact, case-sensitive name.
fn is_constant(expr: &Node<'_>, name: &str) -> bool {
    let Node::ExprConstFetch(const_fetch) = expr else {
        return false;
    };
    single_name_part(const_fetch.r#const.as_ref()).is_some_and(|part| text(part.value) == name)
}

fn argument_expr<'t, 'a>(arguments: &'t [Node<'a>], index: usize) -> Option<&'t Node<'a>> {
    match arguments.get(index)? {
        Node::Argument(argument) => argument.expr.as_ref(),
        _ => None,
    }
}

fn is_empty_block(node: Option<&Node<'_>>) -> bool {
    matches!(node, Some(Node::StmtStmtList(block)) if block.stmts.as_ref().is_none_or(|stmts| stmts.is_empty()))
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::RemovePhpVersionCheck;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(
            &RemovePhpVersionCheck::with_version(Some(Version::new(8, 1))),
            source,
            expected,
        );
    }

    #[test]
    fn unwraps_a_version_id_check_the_minimum_always_passes() {
        check(
            "<?php\nfunction run()\n{\n    if (PHP_VERSION_ID >= 80000) {\n        echo 'new';\n    }\n}",
            "<?php\nfunction run()\n{\n    echo 'new';\n}",
        );
    }

    #[test]
    fn removes_a_version_id_check_the_minimum_always_fails() {
        check(
            "<?php\nfunction run()\n{\n    if (PHP_VERSION_ID < 80000) {\n        return;\n    }\n    echo 'new';\n}",
            "<?php\nfunction run()\n{\n    echo 'new';\n}",
        );
    }

    #[test]
    fn reads_a_yoda_version_id_check() {
        check(
            "<?php\necho 0;\nif (80000 > PHP_VERSION_ID) {\n    return;\n}\necho 'new';",
            "<?php\necho 0;\necho 'new';",
        );
    }

    #[test]
    fn keeps_a_check_the_minimum_version_itself_fails() {
        check(
            "<?php\nif (PHP_VERSION_ID > 80100) {\n    echo 'new';\n}",
            "<?php\nif (PHP_VERSION_ID > 80100) {\n    echo 'new';\n}",
        );
    }

    #[test]
    fn keeps_a_check_against_a_version_above_the_minimum() {
        check(
            "<?php\nif (PHP_VERSION_ID >= 80200) {\n    echo 'new';\n}",
            "<?php\nif (PHP_VERSION_ID >= 80200) {\n    echo 'new';\n}",
        );
    }

    #[test]
    fn removes_an_empty_undecided_check() {
        check(
            "<?php\necho 0;\nif (PHP_VERSION_ID > 80100) {\n}\necho 'new';",
            "<?php\necho 0;\necho 'new';",
        );
    }

    #[test]
    fn keeps_the_else_of_a_version_compare_the_minimum_fails() {
        check(
            "<?php\nfunction run()\n{\n    // note\n    if (version_compare(PHP_VERSION, '7.2', '<')) {\n        return 'old';\n    } else {\n        return 'new';\n    }\n}",
            "<?php\nfunction run()\n{\n    // note\n    return 'new';\n}",
        );
    }

    #[test]
    fn reads_a_reversed_version_compare() {
        check(
            "<?php\nif (version_compare('7.2', PHP_VERSION, '<')) {\n    echo 'new';\n} else {\n    echo 'old';\n}",
            "<?php\necho 'new';",
        );
    }

    #[test]
    fn reads_a_version_compare_compared_to_one() {
        check(
            "<?php\nif (1 != version_compare(PHP_VERSION, '7.2', '<')) {\n    echo 'new';\n} else {\n    echo 'old';\n}",
            "<?php\necho 'new';",
        );
    }

    #[test]
    fn keeps_the_body_of_a_reversed_version_compare_loosely_equal_to_one_as_true_1() {
        check(
            "<?php\nif (version_compare('7.2', PHP_VERSION, '<') == 1) {\n    echo 'new';\n} else {\n    echo 'old';\n}",
            "<?php\necho 'new';",
        );
    }

    #[test]
    fn keeps_the_else_of_a_reversed_version_compare_loosely_equal_to_zero() {
        check(
            "<?php\nif (0 == version_compare('7.2', PHP_VERSION, '<')) {\n    echo 'old';\n} else {\n    echo 'new';\n}",
            "<?php\necho 'new';",
        );
    }

    #[test]
    fn keeps_a_reversed_version_compare_strictly_compared_to_one() {
        check(
            "<?php\nif (version_compare('7.2', PHP_VERSION, '<') === 1) {\n    echo 'new';\n}",
            "<?php\nif (version_compare('7.2', PHP_VERSION, '<') === 1) {\n    echo 'new';\n}",
        );
    }

    #[test]
    fn reads_a_two_argument_version_compare_sign() {
        check(
            "<?php\nif (version_compare(PHP_VERSION, '8.0.0') >= 0) {\n    echo 'new';\n}",
            "<?php\necho 'new';",
        );
    }

    #[test]
    fn reads_the_major_version() {
        check(
            "<?php\necho 0;\nif (PHP_MAJOR_VERSION < 8) {\n    echo 'old';\n}\necho 'new';",
            "<?php\necho 0;\necho 'new';",
        );
    }

    #[test]
    fn keeps_a_version_compare_against_a_later_version() {
        check(
            "<?php\nif (version_compare(PHP_VERSION, '8.4', '<')) {\n    echo 'old';\n}",
            "<?php\nif (version_compare(PHP_VERSION, '8.4', '<')) {\n    echo 'old';\n}",
        );
    }

    #[test]
    fn keeps_a_bool_version() {
        check(
            "<?php\nif (version_compare(PHP_VERSION, true, '<')) {\n    echo 'old';\n}",
            "<?php\nif (version_compare(PHP_VERSION, true, '<')) {\n    echo 'old';\n}",
        );
    }

    #[test]
    fn keeps_a_float_version_with_a_trailing_zero() {
        check(
            "<?php\nif (version_compare(PHP_VERSION, 7.10, '<')) {\n    echo 'old';\n}",
            "<?php\nif (version_compare(PHP_VERSION, 7.10, '<')) {\n    echo 'old';\n}",
        );
    }

    #[test]
    fn keeps_a_failing_check_followed_by_an_elseif() {
        check(
            "<?php\nif (PHP_VERSION_ID < 70000) {\n    echo 1;\n} elseif ($a) {\n    echo 2;\n}",
            "<?php\nif (PHP_VERSION_ID < 70000) {\n    echo 1;\n} elseif ($a) {\n    echo 2;\n}",
        );
    }

    #[test]
    fn keeps_a_lowercase_constant_which_is_no_version_constant() {
        check(
            "<?php\nif (php_version_id < 80000) {\n    echo 1;\n}",
            "<?php\nif (php_version_id < 80000) {\n    echo 1;\n}",
        );
    }
}
