//! Casts a non-string needle passed to strpos() and its siblings to string. PHP 7.3 deprecates a non-string
//! needle, which older versions read as the ordinal value of a character, in favour of reading it as a
//! string as PHP 8 does - the cast settles on that reading.
//!
//! Rector casts every needle PHPStan cannot prove a string, unknown ones included; here only a needle
//! provably holding a number, bool or null is cast - such a literal, a variable assigned one and never
//! written again, a comparison or other bool operation, or an int, float or bool cast.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Arena, ExprCastString, ExprFunctionCall, IntoNode, Node};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, leading_token, set_leading_trivia};
use rustor_base::rule::internal::{funccall, literalvariable, nullargument, precedence, tokens};

/// The functions whose second parameter is a needle.
const NEEDLE_FUNCTIONS: &[&str] = &[
    "strpos", "strrpos", "stripos", "strripos", "strstr", "strchr", "strrchr", "stristr",
];

/// Rewrites `strpos($haystack, 5)` to `strpos($haystack, (string) 5)`.
#[derive(Default)]
pub struct StringifyStrNeedles {
    php_version: Option<Version>,
}

impl StringifyStrNeedles {
    pub fn new(php_version: Option<Version>) -> Self {
        StringifyStrNeedles { php_version }
    }
}

impl Rule for StringifyStrNeedles {
    fn name(&self) -> &'static str {
        "stringify-str-needles"
    }

    fn needles(&self) -> &'static [&'static str] {
        &[
            "strpos", "strrpos", "stripos", "strripos", "strstr", "strchr", "strrchr", "stristr",
        ]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 3)))
        {
            return false;
        }

        let mut casts: HashSet<usize> = HashSet::new();
        {
            let tree = &*root;
            // the variables known to hold a scalar literal, per call shape - function and argument count -
            // looked up once a call of that shape passes one
            let mut scalar_variables: HashMap<(&str, usize), HashMap<usize, &Node<'_>>> = HashMap::new();
            inspect(tree, &mut |node| {
                let Some((function, call)) = NEEDLE_FUNCTIONS
                    .iter()
                    .find_map(|function| Some((*function, nullargument::called(node, function)?)))
                else {
                    return true;
                };
                let Some(needle) =
                    nullargument::find(call, "needle", Some(1)).and_then(|argument| argument.expr.as_ref())
                else {
                    return true;
                };
                if let Node::ExprVariable(variable) = needle
                    && nullargument::positional(call)
                {
                    let count = call.args.as_deref().unwrap_or_default().len();
                    let known = scalar_variables.entry((function, count)).or_insert_with(|| {
                        literalvariable::arguments(tree, function, count, 1, &is_non_string_literal)
                    });
                    if !known.contains_key(&literalvariable::address(variable)) {
                        return true;
                    }
                } else if !is_non_string(needle) {
                    return true;
                }
                casts.insert(address(call));
                true
            });
        }
        if casts.is_empty() {
            return false;
        }

        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::ExprFunctionCall(call) = node
                && casts.contains(&address(call))
                && let Some(argument) = nullargument::find_mut(call, "needle", Some(1))
                && let Some(needle) = argument.expr.take()
            {
                argument.expr = Some(string_cast(arena, needle));
                changed = true;
            }
            true
        });
        changed
    }
}

fn address(call: &ExprFunctionCall<'_>) -> usize {
    std::ptr::from_ref(call) as usize
}

/// Whether an expression is a number, bool or null literal.
fn is_non_string_literal(expr: &Node<'_>) -> bool {
    match expr {
        Node::ScalarLnumber(_) | Node::ScalarDnumber(_) => true,
        Node::ExprUnaryMinus(minus) => minus.expr.as_ref().is_some_and(is_number),
        Node::ExprUnaryPlus(plus) => plus.expr.as_ref().is_some_and(is_number),
        _ => {
            funccall::is_constant(expr, "true")
                || funccall::is_constant(expr, "false")
                || funccall::is_constant(expr, "null")
        }
    }
}

fn is_number(expr: &Node<'_>) -> bool {
    matches!(expr, Node::ScalarLnumber(_) | Node::ScalarDnumber(_))
}

/// Whether an expression always yields a number, bool or null.
fn is_non_string(expr: &Node<'_>) -> bool {
    matches!(
        expr,
        Node::ExprBinaryEqual(_)
            | Node::ExprBinaryNotEqual(_)
            | Node::ExprBinaryIdentical(_)
            | Node::ExprBinaryNotIdentical(_)
            | Node::ExprBinarySmaller(_)
            | Node::ExprBinarySmallerOrEqual(_)
            | Node::ExprBinaryGreater(_)
            | Node::ExprBinaryGreaterOrEqual(_)
            | Node::ExprBinaryBooleanAnd(_)
            | Node::ExprBinaryBooleanOr(_)
            | Node::ExprBinaryLogicalAnd(_)
            | Node::ExprBinaryLogicalOr(_)
            | Node::ExprBinaryLogicalXor(_)
            | Node::ExprBooleanNot(_)
            | Node::ExprInstanceOf(_)
            | Node::ExprIsset(_)
            | Node::ExprEmpty(_)
            | Node::ExprCastInt(_)
            | Node::ExprCastDouble(_)
            | Node::ExprCastBool(_)
    ) || is_non_string_literal(expr)
}

/// Wraps the needle in `(string)`, parenthesized when it is an operator a cast would bind to only the first
/// operand of.
fn string_cast<'a>(arena: &'a Arena, mut needle: Node<'a>) -> Node<'a> {
    let mut cast_token = tokens::token(arena, TokenId::T_STRING_CAST, "(string)");
    if let Some(leading) = leading_token(&needle) {
        cast_token = tokens::with_trivia(arena, cast_token, leading.free_floating);
        set_leading_trivia(arena, &mut needle, None);
    }
    if precedence::level(&needle) < precedence::UNARY && !matches!(needle, Node::ExprBooleanNot(_)) {
        needle = precedence::wrap(arena, needle);
    }
    set_leading_trivia(arena, &mut needle, tokens::whitespace(arena, " "));
    ExprCastString {
        cast_tkn: Some(cast_token),
        expr: Some(needle),
        ..Default::default()
    }
    .node(arena)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&StringifyStrNeedles::default(), source, expected);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php strpos($path, 5);";
        assert_rule(&StringifyStrNeedles::new(Some(Version::new(7, 2))), source, source);
    }

    #[test]
    fn casts_an_integer_needle() {
        check(r"<?php strpos($path, 5);", r"<?php strpos($path, (string) 5);");
    }

    #[test]
    fn casts_a_negative_number_needle() {
        check(r"<?php stristr($path, -1.5);", r"<?php stristr($path, (string) -1.5);");
    }

    #[test]
    fn casts_a_variable_holding_an_integer() {
        check(
            r"<?php function run() { $needle = 5; return strpos('725', $needle); }",
            r"<?php function run() { $needle = 5; return strpos('725', (string) $needle); }",
        );
    }

    #[test]
    fn parenthesizes_a_comparison_needle() {
        check(
            r#"<?php stripos($haystack, (string) "'" === false);"#,
            r#"<?php stripos($haystack, (string) ((string) "'" === false));"#,
        );
    }

    #[test]
    fn casts_a_negated_needle_without_parentheses() {
        check(
            r"<?php strrpos($haystack, !$flag);",
            r"<?php strrpos($haystack, (string) !$flag);",
        );
    }

    #[test]
    fn casts_a_named_needle() {
        check(
            r"<?php strpos(needle: 5, haystack: $path);",
            r"<?php strpos(needle: (string) 5, haystack: $path);",
        );
    }

    #[test]
    fn keeps_a_string_needle() {
        check(r"<?php strpos($path, 'http');", r"<?php strpos($path, 'http');");
    }

    #[test]
    fn keeps_a_variable_holding_a_string() {
        check(
            r"<?php function run() { $needle = '5'; return strpos('725', $needle); }",
            r"<?php function run() { $needle = '5'; return strpos('725', $needle); }",
        );
    }

    #[test]
    fn keeps_an_unknown_needle() {
        check(
            r"<?php function run($needle) { return strpos('725', $needle); }",
            r"<?php function run($needle) { return strpos('725', $needle); }",
        );
    }

    #[test]
    fn keeps_a_constant_needle() {
        check(r#"<?php strstr("test", PHP_EOL);"#, r#"<?php strstr("test", PHP_EOL);"#);
    }

    #[test]
    fn keeps_another_function() {
        check(r"<?php str_contains($path, 5);", r"<?php str_contains($path, 5);");
    }
}
