//! Turns `==`/`!=` into `===`/`!==` when both operands provably share one
//! scalar type: bool, int or float. Strings count only when one side is a
//! non-numeric literal or a `::class`, since two numeric strings compare as
//! numbers under `==`. A call to a native function is typed by its PHP 8.0+
//! signature, also through a local it seeds.

use std::collections::HashSet;

use php_parser::ast::{ExprBinaryIdentical, ExprBinaryNotIdentical, ExprClassConstFetch, IntoNode, Node};
use php_parser::token::{Token, TokenId};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nativetype::{Kind, Resolver};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::{nativefunction, nodewalk, phpstring, tokens};

/// Replaces a loose comparison of same-typed scalars with a strict one.
#[derive(Default)]
pub struct UseIdenticalOverEqualWithSameType {
    php_version: Option<Version>,
}

impl UseIdenticalOverEqualWithSameType {
    pub fn new(php_version: Option<Version>) -> Self {
        UseIdenticalOverEqualWithSameType { php_version }
    }
}

impl Rule for UseIdenticalOverEqualWithSameType {
    fn name(&self) -> &'static str {
        "use-identical-over-equal-with-same-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let native_functions = self
            .php_version
            .is_none_or(|version| !version.less(&Version::new(8, 0)));
        let same_typed = same_typed_comparisons(root, native_functions);
        if same_typed.is_empty() {
            return false;
        }
        let arena = context.arena;
        let operator = |original: Option<&Token<'a>>, id: TokenId, value: &str| {
            Some(tokens::with_trivia(
                arena,
                tokens::token(arena, id, value),
                original.and_then(|token| token.free_floating),
            ))
        };
        let mut changed = false;
        nodewalk::replace(root, &mut |node| {
            if !same_typed.contains(&address(node)) {
                return None;
            }
            let replacement = match node {
                Node::ExprBinaryEqual(comparison) => Some(
                    ExprBinaryIdentical {
                        left: comparison.left.take(),
                        op_tkn: operator(comparison.op_tkn, TokenId::T_IS_IDENTICAL, "==="),
                        right: comparison.right.take(),
                        ..Default::default()
                    }
                    .node(arena),
                ),
                Node::ExprBinaryNotEqual(comparison) => Some(
                    ExprBinaryNotIdentical {
                        left: comparison.left.take(),
                        op_tkn: operator(comparison.op_tkn, TokenId::T_IS_NOT_IDENTICAL, "!=="),
                        right: comparison.right.take(),
                        ..Default::default()
                    }
                    .node(arena),
                ),
                _ => None,
            };
            changed |= replacement.is_some();
            replacement
        });
        changed
    }
}

/// The loose comparisons, by address, whose operands share one scalar type.
fn same_typed_comparisons(root: &Node<'_>, native_functions: bool) -> HashSet<usize> {
    let types = Types {
        resolver: Resolver::new(root),
        native_functions,
    };
    let mut found = HashSet::new();
    nodewalk::inspect(root, &mut |node| {
        let operands = match node {
            Node::ExprBinaryEqual(comparison) => (comparison.left.as_ref(), comparison.right.as_ref()),
            Node::ExprBinaryNotEqual(comparison) => (comparison.left.as_ref(), comparison.right.as_ref()),
            _ => return true,
        };
        if let (Some(left), Some(right)) = operands
            && have_same_type(left, right, &types)
        {
            found.insert(address(node));
        }
        true
    });
    found
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

fn have_same_type(left: &Node<'_>, right: &Node<'_>, types: &Types<'_, '_>) -> bool {
    let left_kind = types.kind(Some(left));
    if left_kind != types.kind(Some(right)) {
        return false;
    }
    match left_kind {
        Kind::Bool | Kind::Int | Kind::Float => true,
        Kind::String => is_non_numeric_string(left) || is_non_numeric_string(right),
        _ => false,
    }
}

/// The native type resolver, extended for this rule.
struct Types<'t, 'a> {
    resolver: Resolver<'t, 'a>,
    /// Whether native functions are typed by their PHP 8.0+ signatures
    native_functions: bool,
}

impl Types<'_, '_> {
    /// Extends the native type resolver with a ternary whose branches agree, a
    /// `::class` fetch, a native function call and a local only its seed writes.
    fn kind(&self, expr: Option<&Node<'_>>) -> Kind {
        let Some(expr) = expr else {
            return Kind::Unknown;
        };
        match expr {
            Node::ExprBrackets(brackets) => return self.kind(brackets.expr.as_ref()),
            Node::ExprTernary(ternary) => {
                if ternary.if_true.is_none() {
                    return Kind::Unknown;
                }
                let branch_kind = self.kind(ternary.if_true.as_ref());
                if branch_kind != self.kind(ternary.if_false.as_ref()) {
                    return Kind::Unknown;
                }
                return branch_kind;
            }
            Node::ExprClassConstFetch(fetch) if is_class_name_fetch(fetch) => return Kind::String,
            Node::ExprFunctionCall(_) if self.native_functions => {
                if let Some(kind) = nativefunction::return_type(expr).and_then(scalar_kind) {
                    return kind;
                }
            }
            _ => {}
        }
        let kind = self.resolver.kind(expr);
        if kind != Kind::Unknown {
            return kind;
        }
        if matches!(expr, Node::ExprVariable(_))
            && let Some(value) = self.resolver.value(expr)
        {
            return self.kind(Some(value));
        }
        Kind::Unknown
    }
}

fn scalar_kind(type_name: &str) -> Option<Kind> {
    match type_name {
        "int" => Some(Kind::Int),
        "float" => Some(Kind::Float),
        "string" => Some(Kind::String),
        _ => None,
    }
}

fn is_class_name_fetch(fetch: &ExprClassConstFetch<'_>) -> bool {
    identifier_name(fetch.r#const.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("class"))
}

/// Whether an expression is a string PHP never reads as a number: a literal
/// that does not parse as one, or a class name.
fn is_non_numeric_string(expr: &Node<'_>) -> bool {
    match expr {
        Node::ExprBrackets(brackets) => brackets.expr.as_ref().is_some_and(is_non_numeric_string),
        Node::ExprClassConstFetch(fetch) => is_class_name_fetch(fetch),
        Node::ScalarString(literal) => {
            let Some((value, _)) = phpstring::decode(literal.value.unwrap_or_default()) else {
                return false;
            };
            !parses_as_float(&String::from_utf8_lossy(&value))
        }
        _ => false,
    }
}

/// Whether text parses like Go's `strconv.ParseFloat` after trimming spaces: a
/// decimal or hexadecimal float, an infinity or NaN, in range.
fn parses_as_float(text: &str) -> bool {
    let trimmed = text.trim();
    let unsigned = trimmed.strip_prefix(['+', '-']).unwrap_or(trimmed);
    let lower = unsigned.to_ascii_lowercase();
    if lower == "inf" || lower == "infinity" || lower == "nan" {
        return true;
    }
    if let Some(hex) = lower.strip_prefix("0x") {
        return parses_as_hex_float(hex);
    }
    if !unsigned
        .bytes()
        .all(|byte| byte.is_ascii_digit() || matches!(byte, b'.' | b'e' | b'E' | b'+' | b'-'))
    {
        return false;
    }
    trimmed.parse::<f64>().is_ok_and(f64::is_finite)
}

/// Whether text after `0x` is a hexadecimal float, which requires a `p` exponent.
fn parses_as_hex_float(hex: &str) -> bool {
    let hex = hex.replace('_', "");
    let Some((mantissa, exponent)) = hex.split_once('p') else {
        return false;
    };
    let digits = mantissa.replacen('.', "", 1);
    let exponent = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
    !digits.is_empty()
        && digits.bytes().all(|byte| byte.is_ascii_hexdigit())
        && !exponent.is_empty()
        && exponent.bytes().all(|byte| byte.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::UseIdenticalOverEqualWithSameType;
    use php_parser::version::Version;
    use rustor_base::testing::assert_rule;

    fn assert(source: &str, expected: &str) {
        assert_rule(&UseIdenticalOverEqualWithSameType::default(), source, expected);
    }

    #[test]
    fn rewrites_int_params() {
        assert(
            "<?php\nfunction run(int $first, int $second) {\n    $isSame = $first == $second;\n    $isDifferent = $first != $second;\n}",
            "<?php\nfunction run(int $first, int $second) {\n    $isSame = $first === $second;\n    $isDifferent = $first !== $second;\n}",
        );
    }

    #[test]
    fn rewrites_a_bool_method_against_true() {
        assert(
            "<?php\nclass Foo {\n    public function run() {\n        return $this->value() == true;\n    }\n    private function value(): bool { return true; }\n}",
            "<?php\nclass Foo {\n    public function run() {\n        return $this->value() === true;\n    }\n    private function value(): bool { return true; }\n}",
        );
    }

    #[test]
    fn rewrites_a_float_method_against_a_float_literal() {
        assert(
            "<?php\nclass Foo {\n    public function run() {\n        return $this->value() == 1.0;\n    }\n    private function value(): float { return 1.0; }\n}",
            "<?php\nclass Foo {\n    public function run() {\n        return $this->value() === 1.0;\n    }\n    private function value(): float { return 1.0; }\n}",
        );
    }

    #[test]
    fn rewrites_bracketed_int_ternaries() {
        assert(
            "<?php\nif ((true ? 1 : 0) != (true ? 1 : 0)) {\n}",
            "<?php\nif ((true ? 1 : 0) !== (true ? 1 : 0)) {\n}",
        );
    }

    #[test]
    fn rewrites_a_string_against_a_non_numeric_literal() {
        assert(
            "<?php\nclass Foo {\n    public function run() {\n        return $this->value() == 'hi';\n    }\n    private function value(): string { return 'hello'; }\n}",
            "<?php\nclass Foo {\n    public function run() {\n        return $this->value() === 'hi';\n    }\n    private function value(): string { return 'hello'; }\n}",
        );
    }

    #[test]
    fn rewrites_a_class_name_fetch_against_a_literal() {
        assert(
            "<?php\nabstract class Foo {\n    public function run() {\n        return 'SomeClass' == $this::class;\n    }\n}",
            "<?php\nabstract class Foo {\n    public function run() {\n        return 'SomeClass' === $this::class;\n    }\n}",
        );
    }

    #[test]
    fn rewrites_native_function_calls() {
        assert(
            "<?php\nfunction run($user, $current, $default) {\n    if (strtolower((string) $user) == 'admin') {\n    }\n    return strcasecmp((string) $current, $default) == 0;\n}",
            "<?php\nfunction run($user, $current, $default) {\n    if (strtolower((string) $user) === 'admin') {\n    }\n    return strcasecmp((string) $current, $default) === 0;\n}",
        );
    }

    #[test]
    fn rewrites_a_local_seeded_by_a_native_function_call() {
        assert(
            "<?php\nfunction run($object_guid) {\n    $hex_guid = bin2hex($object_guid);\n\n    if ($hex_guid == '') {\n        return '';\n    }\n}",
            "<?php\nfunction run($object_guid) {\n    $hex_guid = bin2hex($object_guid);\n\n    if ($hex_guid === '') {\n        return '';\n    }\n}",
        );
    }

    #[test]
    fn keeps_native_function_calls_before_php_8() {
        let rule = UseIdenticalOverEqualWithSameType::new(Some(Version::new(7, 4)));
        let source = "<?php\nfunction run($text) {\n    return substr($text, 5) == '';\n}";
        assert_rule(&rule, source, source);
    }

    #[test]
    fn keeps_a_local_written_after_its_native_function_seed() {
        let source = "<?php\nfunction run($object_guid) {\n    $hex_guid = bin2hex($object_guid);\n    if (rand(0, 1)) {\n        $hex_guid = null;\n    }\n    return $hex_guid == '';\n}";
        assert(source, source);
    }

    #[test]
    fn keeps_a_local_read_before_its_native_function_seed() {
        let source = "<?php\nfunction run($object_guid) {\n    $empty = $hex_guid == '';\n    $hex_guid = bin2hex($object_guid);\n}";
        assert(source, source);
    }

    #[test]
    fn keeps_a_namespaced_or_unknown_function_call() {
        let source = "<?php\nfunction run($text) {\n    return \\Foo\\strtolower($text) == 'admin' || custom($text) == 'admin';\n}";
        assert(source, source);
    }

    #[test]
    fn keeps_two_string_params_numeric_strings_compare_as_numbers() {
        assert(
            "<?php\nfunction run(string $first, string $second) {\n    return $first == $second;\n}",
            "<?php\nfunction run(string $first, string $second) {\n    return $first == $second;\n}",
        );
    }

    #[test]
    fn keeps_a_string_against_a_numeric_literal() {
        assert(
            "<?php\nfunction run(string $first) {\n    return $first == '1e3';\n}",
            "<?php\nfunction run(string $first) {\n    return $first == '1e3';\n}",
        );
    }

    #[test]
    fn keeps_a_bool_against_a_nullable_local() {
        assert(
            "<?php\nfunction run() {\n    $value = rand(0, 1) ? 1.0 : null;\n    var_dump(true == $value);\n}",
            "<?php\nfunction run() {\n    $value = rand(0, 1) ? 1.0 : null;\n    var_dump(true == $value);\n}",
        );
    }

    #[test]
    fn keeps_objects() {
        assert(
            "<?php\nfunction run(\\stdClass $first, \\stdClass $second) {\n    return $first == $second;\n}",
            "<?php\nfunction run(\\stdClass $first, \\stdClass $second) {\n    return $first == $second;\n}",
        );
    }

    #[test]
    fn keeps_arrays_that_may_hold_objects() {
        assert(
            "<?php\nfunction run(\\stdClass $first, \\stdClass $second) {\n    return [$first] == [$second];\n}",
            "<?php\nfunction run(\\stdClass $first, \\stdClass $second) {\n    return [$first] == [$second];\n}",
        );
    }

    #[test]
    fn keeps_params_typed_only_in_a_docblock() {
        assert(
            "<?php\n/** @param int $first */\nfunction run($first, int $second) {\n    return $first == $second;\n}",
            "<?php\n/** @param int $first */\nfunction run($first, int $second) {\n    return $first == $second;\n}",
        );
    }

    #[test]
    fn keeps_union_params() {
        assert(
            "<?php\nfunction run(int|string $first, int|string $second) {\n    return $first == $second;\n}",
            "<?php\nfunction run(int|string $first, int|string $second) {\n    return $first == $second;\n}",
        );
    }

    #[test]
    fn keeps_an_int_against_a_float() {
        assert(
            "<?php\nfunction run(int $first, float $second) {\n    return $first == $second;\n}",
            "<?php\nfunction run(int $first, float $second) {\n    return $first == $second;\n}",
        );
    }
}
