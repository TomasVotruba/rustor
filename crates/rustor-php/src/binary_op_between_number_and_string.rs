//! Replaces a non-numeric string operand of a binary operation on a number
//! with `0` (or `0.0` beside a float): `5 + 'hi'` becomes `5 + 0`, which PHP 7
//! evaluated anyway after a warning and PHP 8 rejects with a TypeError. Only
//! the arithmetic and bitwise operators are covered. The number's native type
//! must be certain - a nullable one counts once a `!== null` or `!is_null()`
//! guard rules null out - and the string a literal, or a local assigned only
//! that literal, that is_numeric() rejects and that casts to zero: `'100px'`
//! counts as 100 and is kept, like Rector.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Arena, IntoNode, Node, ScalarDnumber, ScalarLnumber};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::flow::Kind;
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::localvalue::Values;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, leading_token};
use rustor_base::rule::internal::phpstring;
use rustor_base::rule::internal::tokens;
use rustor_base::rule::internal::types::Types;

/// Replaces non-numeric string operands of number arithmetic with zero.
#[derive(Default)]
pub struct BinaryOpBetweenNumberAndString {
    pub php_version: Option<Version>,
}

impl BinaryOpBetweenNumberAndString {
    pub fn new(php_version: Option<Version>) -> Self {
        BinaryOpBetweenNumberAndString { php_version }
    }
}

/// Which operand of an operation becomes zero, and of which kind.
#[derive(Clone, Copy)]
struct Zero {
    left: bool,
    kind: Kind,
}

impl Rule for BinaryOpBetweenNumberAndString {
    fn name(&self) -> &'static str {
        "binary-op-between-number-and-string"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 1)))
        {
            return false;
        }
        let mut zeros = HashMap::new();
        {
            let resolver = Values::new(root, context);
            let kinds = context.file_object_types(root);
            walk(root, &(&resolver, &kinds), &HashSet::new(), &mut zeros);
        }
        if zeros.is_empty() {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Some(&zero) = zeros.get(&node_id(node))
                && let Some((left, right)) = operands_mut(node)
            {
                let slot = if zero.left { left } else { right };
                if let Some(operand) = slot.as_ref() {
                    let trivia = leading_token(operand).and_then(|token| token.free_floating);
                    *slot = Some(zero_literal(context.arena, zero.kind, trivia));
                    changed = true;
                }
            }
            true
        });
        changed
    }
}

/// Collects the operations under node to rewrite, non_null naming the
/// variables a guard around them has proven not null.
/// The values the locals were assigned and the types of the flow pass.
type Sources<'r, 't, 'a> = (&'r Values<'t, 'a>, &'r Types<'t>);

fn walk(node: &Node<'_>, resolver: &Sources<'_, '_, '_>, non_null: &HashSet<String>, zeros: &mut HashMap<usize, Zero>) {
    inspect(node, &mut |child| {
        if std::ptr::eq(child, node) {
            decide(child, resolver, non_null, zeros);
            return true;
        }
        match child {
            Node::StmtFunction(_) | Node::StmtClassMethod(_) | Node::ExprClosure(_) | Node::ExprArrowFunction(_) => {
                walk(child, resolver, &HashSet::new(), zeros);
                return false;
            }
            Node::ExprBinaryBooleanAnd(and) => {
                if let Some(left) = &and.left {
                    walk(left, resolver, non_null, zeros);
                }
                if let Some(right) = &and.right {
                    walk(right, resolver, &with_guards(non_null, and.left.as_ref()), zeros);
                }
                return false;
            }
            Node::StmtIf(statement) => {
                if let Some(cond) = &statement.cond {
                    walk(cond, resolver, non_null, zeros);
                }
                if let Some(body) = &statement.stmt {
                    walk(body, resolver, &with_guards(non_null, statement.cond.as_ref()), zeros);
                }
                for else_if in statement.else_if.iter().flatten() {
                    walk(else_if, resolver, non_null, zeros);
                }
                if let Some(else_branch) = &statement.r#else {
                    walk(else_branch, resolver, non_null, zeros);
                }
                return false;
            }
            _ => {}
        }
        decide(child, resolver, non_null, zeros);
        true
    });
}

/// Picks the string operand of one binary operation to replace.
fn decide(
    node: &Node<'_>,
    resolver: &Sources<'_, '_, '_>,
    non_null: &HashSet<String>,
    zeros: &mut HashMap<usize, Zero>,
) {
    let Some((Some(left), Some(right))) = operands(node) else {
        return;
    };
    // an array element's number type only comes from a docblock shape
    if matches!(left, Node::ExprArrayDimFetch(_)) || matches!(right, Node::ExprArrayDimFetch(_)) {
        return;
    }
    if let Some(kind) = zero_for(resolver, non_null, left, right) {
        zeros.insert(node_id(node), Zero { left: true, kind });
    } else if let Some(kind) = zero_for(resolver, non_null, right, left) {
        zeros.insert(node_id(node), Zero { left: false, kind });
    }
}

/// Adds the variables a condition proves not null when it holds.
fn with_guards(non_null: &HashSet<String>, cond: Option<&Node<'_>>) -> HashSet<String> {
    let mut guarded = non_null.clone();
    if let Some(cond) = cond {
        collect_guards(cond, &mut guarded);
    }
    guarded
}

fn collect_guards(cond: &Node<'_>, guarded: &mut HashSet<String>) {
    match cond {
        Node::ExprBrackets(brackets) => {
            if let Some(expr) = &brackets.expr {
                collect_guards(expr, guarded);
            }
        }
        Node::ExprBinaryBooleanAnd(and) => {
            for side in [&and.left, &and.right].into_iter().flatten() {
                collect_guards(side, guarded);
            }
        }
        Node::ExprBinaryNotIdentical(comparison) => {
            let (Some(left), Some(right)) = (&comparison.left, &comparison.right) else {
                return;
            };
            if funccall::is_constant(right, "null") {
                add_variable(left, guarded);
            } else if funccall::is_constant(left, "null") {
                add_variable(right, guarded);
            }
        }
        Node::ExprBooleanNot(not) => {
            if let Some(call) = not.expr.as_ref().and_then(|expr| funccall::named(expr, "is_null", 1))
                && let Some(Node::Argument(argument)) = call.args.as_deref().and_then(<[_]>::first)
                && let Some(expr) = &argument.expr
            {
                add_variable(expr, guarded);
            }
        }
        _ => {}
    }
}

fn add_variable(expr: &Node<'_>, guarded: &mut HashSet<String>) {
    if let Node::ExprVariable(variable) = expr
        && let Some(name) = identifier_name(variable.name.as_ref())
    {
        guarded.insert(name.to_string());
    }
}

macro_rules! operand_slots {
    ($node:expr, $($method:ident)?) => {
        match $node {
            Node::ExprBinaryPlus(binary) => Some((&$($method)? binary.left, &$($method)? binary.right)),
            Node::ExprBinaryMinus(binary) => Some((&$($method)? binary.left, &$($method)? binary.right)),
            Node::ExprBinaryMul(binary) => Some((&$($method)? binary.left, &$($method)? binary.right)),
            Node::ExprBinaryDiv(binary) => Some((&$($method)? binary.left, &$($method)? binary.right)),
            Node::ExprBinaryMod(binary) => Some((&$($method)? binary.left, &$($method)? binary.right)),
            Node::ExprBinaryPow(binary) => Some((&$($method)? binary.left, &$($method)? binary.right)),
            Node::ExprBinaryBitwiseAnd(binary) => Some((&$($method)? binary.left, &$($method)? binary.right)),
            Node::ExprBinaryBitwiseOr(binary) => Some((&$($method)? binary.left, &$($method)? binary.right)),
            Node::ExprBinaryBitwiseXor(binary) => Some((&$($method)? binary.left, &$($method)? binary.right)),
            Node::ExprBinaryShiftLeft(binary) => Some((&$($method)? binary.left, &$($method)? binary.right)),
            Node::ExprBinaryShiftRight(binary) => Some((&$($method)? binary.left, &$($method)? binary.right)),
            _ => None,
        }
    };
}

/// The operands of an arithmetic or bitwise operation.
fn operands<'t, 'a>(node: &'t Node<'a>) -> Option<(Option<&'t Node<'a>>, Option<&'t Node<'a>>)> {
    operand_slots!(node,).map(|(left, right)| (left.as_ref(), right.as_ref()))
}

/// The operand slots of an arithmetic or bitwise operation.
fn operands_mut<'t, 'a>(node: &'t mut Node<'a>) -> Option<(&'t mut Option<Node<'a>>, &'t mut Option<Node<'a>>)> {
    operand_slots!(node, mut)
}

/// The kind of zero to put in place of a non-numeric string operand beside a
/// number operand.
fn zero_for(
    resolver: &Sources<'_, '_, '_>,
    non_null: &HashSet<String>,
    operand: &Node<'_>,
    other: &Node<'_>,
) -> Option<Kind> {
    if !is_non_numeric_string(resolver, operand) {
        return None;
    }
    let mut kind = resolver.1.kind(other);
    if let Node::ExprVariable(variable) = other
        && kind == Kind::Unknown
        && identifier_name(variable.name.as_ref()).is_some_and(|name| non_null.contains(name))
    {
        kind = resolver.1.nullable_kind(other);
    }
    matches!(kind, Kind::Int | Kind::Float).then_some(kind)
}

fn zero_literal<'a>(arena: &'a Arena, kind: Kind, trivia: tokens::Trivia<'a>) -> Node<'a> {
    if kind == Kind::Float {
        let token = tokens::with_trivia(arena, tokens::token(arena, TokenId::T_DNUMBER, "0.0"), trivia);
        return ScalarDnumber {
            number_tkn: Some(token),
            value: token.value,
            ..Default::default()
        }
        .node(arena);
    }
    let token = tokens::with_trivia(arena, tokens::token(arena, TokenId::T_LNUMBER, "0"), trivia);
    ScalarLnumber {
        number_tkn: Some(token),
        value: token.value,
        ..Default::default()
    }
    .node(arena)
}

/// Whether an operand is a string literal, or a local holding only one, that
/// is_numeric() rejects.
fn is_non_numeric_string(resolver: &Sources<'_, '_, '_>, operand: &Node<'_>) -> bool {
    match operand {
        Node::ExprVariable(_) => resolver.0.get(operand).is_some_and(is_non_numeric_literal),
        _ => is_non_numeric_literal(operand),
    }
}

fn is_non_numeric_literal(operand: &Node<'_>) -> bool {
    let Node::ScalarString(literal) = operand else {
        return false;
    };
    if literal.minus_tkn.is_some() {
        return false;
    }
    let Some((value, _)) = phpstring::decode(literal.value.unwrap_or_default()) else {
        return false;
    };
    !is_numeric(&value) && casts_to_zero(&value)
}

/// Whether `(float)` gives zero: no leading number, or one with only zero
/// digits. A nonzero number its exponent underflows counts as nonzero.
fn casts_to_zero(value: &[u8]) -> bool {
    let start = value
        .iter()
        .position(|byte| !matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c))
        .unwrap_or(value.len());
    let mut rest = &value[start..];
    if let [b'+' | b'-', tail @ ..] = rest {
        rest = tail;
    }
    let integer = rest.iter().take_while(|byte| byte.is_ascii_digit()).count();
    let (digits, rest) = rest.split_at(integer);
    let fraction = match rest {
        [b'.', tail @ ..] => &tail[..tail.iter().take_while(|byte| byte.is_ascii_digit()).count()],
        _ => &[],
    };
    digits.iter().chain(fraction).all(|&byte| byte == b'0')
}

/// Matches what is_numeric() accepts: an optionally signed integer or float,
/// with leading and, since PHP 8.0, trailing whitespace.
fn is_numeric(value: &[u8]) -> bool {
    let is_space = |byte: &u8| matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c);
    let start = value.iter().position(|byte| !is_space(byte)).unwrap_or(value.len());
    let end = value
        .iter()
        .rposition(|byte| !is_space(byte))
        .map_or(start, |index| index + 1);
    let mut rest = &value[start..end.max(start)];
    if let [b'+' | b'-', tail @ ..] = rest {
        rest = tail;
    }
    let digits = |bytes: &[u8]| bytes.iter().take_while(|byte| byte.is_ascii_digit()).count();

    let integer = digits(rest);
    rest = &rest[integer..];
    if integer > 0 {
        if let [b'.', tail @ ..] = rest {
            rest = &tail[digits(tail)..];
        }
    } else {
        let [b'.', tail @ ..] = rest else {
            return false;
        };
        let fraction = digits(tail);
        if fraction == 0 {
            return false;
        }
        rest = &tail[fraction..];
    }
    if let [b'e' | b'E', tail @ ..] = rest {
        let tail = match tail {
            [b'+' | b'-', signed @ ..] => signed,
            _ => tail,
        };
        let exponent = digits(tail);
        if exponent == 0 {
            return false;
        }
        rest = &tail[exponent..];
    }
    rest.is_empty()
}

fn node_id(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn assert_default(source: &str, expected: &str) {
        assert_rule(&BinaryOpBetweenNumberAndString::default(), source, expected);
    }

    #[test]
    fn replaces_string_literals_beside_numbers() {
        assert_default(
            "<?php\n$value = 5 + '';\n$value = 5.0 + 'hi';\n$value = 5 * 'Tom';\n$value = 'hi' - 5;\n",
            "<?php\n$value = 5 + 0;\n$value = 5.0 + 0.0;\n$value = 5 * 0;\n$value = 0 - 5;\n",
        );
    }

    #[test]
    fn replaces_a_local_holding_a_non_numeric_string() {
        assert_default(
            "<?php\nfunction run() {\n    $name = 'Tom';\n    $value = 5 * $name;\n}\n",
            "<?php\nfunction run() {\n    $name = 'Tom';\n    $value = 5 * 0;\n}\n",
        );
    }

    #[test]
    fn replaces_beside_an_int_parameter() {
        assert_default(
            "<?php\nfunction run(int $count) {\n    return $count + 'none';\n}\n",
            "<?php\nfunction run(int $count) {\n    return $count + 0;\n}\n",
        );
    }

    #[test]
    fn keeps_numeric_strings_replaces_a_leading_zero_one_is_numeric_rejects() {
        assert_default(
            "<?php\nfunction run() {\n    $number = '123';\n    $value = 5 * $number;\n    $value = 5 * '12';\n    $value = 5 + '0 apples';\n    $value = 5 + ' .5';\n}\n",
            "<?php\nfunction run() {\n    $number = '123';\n    $value = 5 * $number;\n    $value = 5 * '12';\n    $value = 5 + 0;\n    $value = 5 + ' .5';\n}\n",
        );
    }

    #[test]
    fn skips_leading_number() {
        let source = "<?php
final class SkipLeadingNumber
{
    public function run()
    {
        $width = '100px';
        $total = $width + 20;

        return $total + '1.5em';
    }
}
";
        assert_default(source, source);
    }

    #[test]
    fn replaces_a_leading_zero_number() {
        assert_default(
            "<?php\n$value = 5 + '0.0px';\n$value = 5 + '-0x1A';\n$value = 5 + ' 3px';\n",
            "<?php\n$value = 5 + 0;\n$value = 5 + 0;\n$value = 5 + ' 3px';\n",
        );
    }

    #[test]
    fn keeps_a_string_parameter() {
        let source = "<?php\nfunction run(string $any) {\n    return 10 * $any;\n}\n";
        assert_default(source, source);
    }

    #[test]
    fn replaces_in_bitwise_operations_keeps_comparison_logical_concatenation_and_coalesce() {
        assert_default(
            "<?php\nfunction run(int $id, ?int $thumb) {\n    $a = $id !== 'null';\n    $b = $id == '';\n    $c = $id . ' items';\n    $d = $thumb ?? 'n';\n    $e = $id && 'yes';\n    $f = $id << 'x';\n    $g = $id | 'x';\n}\n",
            "<?php\nfunction run(int $id, ?int $thumb) {\n    $a = $id !== 'null';\n    $b = $id == '';\n    $c = $id . ' items';\n    $d = $thumb ?? 'n';\n    $e = $id && 'yes';\n    $f = $id << 0;\n    $g = $id | 0;\n}\n",
        );
    }

    #[test]
    fn replaces_beside_a_nullable_number_a_guard_proves_not_null() {
        assert_default(
            "<?php\nfunction run(?int $id, ?float $rate) {\n    $a = $id !== null && $id + 'null';\n    if (!is_null($rate)) {\n        $b = $rate - '';\n    }\n    $c = $id + 'null';\n}\n",
            "<?php\nfunction run(?int $id, ?float $rate) {\n    $a = $id !== null && $id + 0;\n    if (!is_null($rate)) {\n        $b = $rate - 0.0;\n    }\n    $c = $id + 'null';\n}\n",
        );
    }

    #[test]
    fn keeps_a_docblock_only_number() {
        let source = "<?php\n/**\n * @param int $id\n */\nfunction run($id) {\n    return $id + 'null';\n}\n";
        assert_default(source, source);
    }

    #[test]
    fn keeps_a_magic_line_constant_and_interpolation() {
        let source = "<?php\nfunction run($a) {\n    $value = __LINE__ - 1;\n    $value = 1 - \"x $a\";\n}\n";
        assert_default(source, source);
    }

    #[test]
    fn rewrites_a_local_reassigned_later() {
        assert_default(
            "<?php\nfunction run() {\n    $name = 'Tom';\n    $value = 5 * $name;\n    $name = '7';\n}\n",
            "<?php\nfunction run() {\n    $name = 'Tom';\n    $value = 5 * 0;\n    $name = '7';\n}\n",
        );
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php\n$value = 5 + 'hi';\n";
        assert_rule(
            &BinaryOpBetweenNumberAndString::new(Some(Version::new(7, 0))),
            source,
            source,
        );
    }
}
