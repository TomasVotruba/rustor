//! Narrows a multi-character literal passed to `ord()` to its first byte, since PHP 8.5 deprecates passing
//! more than one byte. A variable provably holding a multi-byte string literal is narrowed too.

use std::collections::HashSet;

use php_parser::ast::{Arena, Argument, ExprArrayDimFetch, IntoNode, Node, ScalarLnumber};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::literalvariable;
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::tokens;

/// Rewrites `ord('abc')` to `ord('abc'[0])` and `ord(123)` to `ord(1)`.
///
/// ord() reads only the first byte, so both keep the result. Only literals are touched, and variables assigned
/// a multi-byte string literal and never written again: any other variable may hold an empty string, where
/// `$value[0]` warns, or a non-string, where indexing reads something else entirely.
#[derive(Default)]
pub struct OrdSingleByte {
    php_version: Option<Version>,
}

impl OrdSingleByte {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_version(php_version: Version) -> Self {
        OrdSingleByte {
            php_version: Some(php_version),
        }
    }
}

impl Rule for OrdSingleByte {
    fn name(&self) -> &'static str {
        "ord-single-byte"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["ord"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 5)))
        {
            return false;
        }

        let known_variables: HashSet<usize> = literalvariable::arguments(root, "ord", 1, 0, &is_multi_byte_string)
            .into_keys()
            .collect();
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if funccall::named(node, "ord", 1).is_none() {
                return true;
            }
            let Node::ExprFunctionCall(call) = node else {
                return true;
            };
            let Some(Node::Argument(argument)) = call.args.as_mut().and_then(|args| args.first_mut()) else {
                return true;
            };
            if let Some(Node::ExprVariable(variable)) = &argument.expr
                && known_variables.contains(&literalvariable::address(variable))
            {
                if let Some(expr) = argument.expr.take() {
                    argument.expr = Some(first_byte(arena, expr));
                    changed = true;
                }
                return true;
            }
            changed |= narrow_argument(arena, argument);
            true
        });
        changed
    }
}

/// Whether the expression is a quoted string literal more than one byte long.
fn is_multi_byte_string(expr: &Node<'_>) -> bool {
    matches!(expr, Node::ScalarString(literal) if decoded_length(text(literal.value)) > 1)
}

/// Builds the `$expr[0]` subscript reading the first byte of a string.
fn first_byte<'a>(arena: &'a Arena, expr: Node<'a>) -> Node<'a> {
    let zero = tokens::token(arena, TokenId::T_LNUMBER, "0");
    ExprArrayDimFetch {
        var: Some(expr),
        open_bracket_tkn: Some(tokens::char_token(arena, b'[')),
        dim: Some(
            ScalarLnumber {
                number_tkn: Some(zero),
                value: zero.value,
                ..Default::default()
            }
            .node(arena),
        ),
        close_bracket_tkn: Some(tokens::char_token(arena, b']')),
        ..Default::default()
    }
    .node(arena)
}

/// Narrows a literal argument to its first byte or digit, reporting whether it did.
fn narrow_argument<'a>(arena: &'a Arena, argument: &mut Argument<'a>) -> bool {
    match &mut argument.expr {
        Some(expr @ Node::ScalarString(_)) => {
            if is_multi_byte_string(expr)
                && let Some(literal) = argument.expr.take()
            {
                argument.expr = Some(first_byte(arena, literal));
                return true;
            }
            false
        }
        Some(Node::ScalarLnumber(literal)) => {
            let Some(value) = parse_int(&text(literal.value).replace('_', "")) else {
                return false;
            };
            let digits = value.to_string();
            if digits.len() <= 1 {
                return false;
            }
            let first_digit = &digits[..1];
            let value: &'a str = arena.alloc_str(first_digit);
            literal.value = Some(value.as_bytes());
            if let Some(token) = literal.number_tkn {
                literal.number_tkn = Some(tokens::with_value(arena, token, first_digit));
            }
            true
        }
        _ => false,
    }
}

/// Parses an integer literal the way Go's `strconv.ParseInt` with base 0 does: a `0x`, `0o` or `0b` prefix, or
/// a leading `0` for octal.
fn parse_int(literal: &str) -> Option<i64> {
    let lower = literal.to_ascii_lowercase();
    let (digits, radix) = if let Some(rest) = lower.strip_prefix("0x") {
        (rest, 16)
    } else if let Some(rest) = lower.strip_prefix("0o") {
        (rest, 8)
    } else if let Some(rest) = lower.strip_prefix("0b") {
        (rest, 2)
    } else if lower.len() > 1 && lower.starts_with('0') {
        (&lower[1..], 8)
    } else {
        (lower.as_str(), 10)
    };
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return None;
    }
    i64::from_str_radix(digits, radix).ok()
}

/// The byte length of a quoted string literal, or 0 when it cannot tell: a double-quoted literal with escapes or
/// interpolation, or a prefixed one.
fn decoded_length(literal: &str) -> usize {
    let bytes = literal.as_bytes();
    if bytes.len() < 2 || bytes[bytes.len() - 1] != bytes[0] {
        return 0;
    }
    let inner = &bytes[1..bytes.len() - 1];
    match bytes[0] {
        b'\'' => {
            let mut length = 0;
            let mut index = 0;
            while index < inner.len() {
                if inner[index] == b'\\' && index + 1 < inner.len() && matches!(inner[index + 1], b'\\' | b'\'') {
                    index += 1;
                }
                length += 1;
                index += 1;
            }
            length
        }
        b'"' => {
            if inner.iter().any(|byte| matches!(byte, b'\\' | b'$')) {
                return 0;
            }
            inner.len()
        }
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&OrdSingleByte::new(), source, expected);
    }

    #[test]
    fn narrows_a_single_quoted_literal() {
        check("<?php echo ord('abc');", "<?php echo ord('abc'[0]);");
    }

    #[test]
    fn narrows_a_plain_double_quoted_literal() {
        check(r#"<?php echo ord("abc");"#, r#"<?php echo ord("abc"[0]);"#);
    }

    #[test]
    fn narrows_an_integer_literal_to_its_first_digit() {
        check("<?php echo ord(123);", "<?php echo ord(1);");
    }

    #[test]
    fn narrows_a_hexadecimal_literal_to_the_first_decimal_digit() {
        check("<?php echo ord(0x1F);", "<?php echo ord(3);");
    }

    #[test]
    fn narrows_a_root_qualified_call() {
        check(r"<?php echo \ord('ab');", r"<?php echo \ord('ab'[0]);");
    }

    #[test]
    fn leaves_a_single_character_untouched() {
        check("<?php echo ord('0');", "<?php echo ord('0');");
    }

    #[test]
    fn leaves_a_single_escaped_character_untouched() {
        check(r"<?php echo ord('\\');", r"<?php echo ord('\\');");
    }

    #[test]
    fn leaves_an_empty_string_untouched() {
        check("<?php echo ord('');", "<?php echo ord('');");
    }

    #[test]
    fn leaves_an_escaped_double_quoted_literal_untouched() {
        check(r#"<?php echo ord("\n");"#, r#"<?php echo ord("\n");"#);
    }

    #[test]
    fn leaves_a_single_digit_untouched() {
        check("<?php echo ord(0);", "<?php echo ord(0);");
    }

    #[test]
    fn narrows_a_variable_assigned_a_multi_byte_string_literal() {
        check(
            "<?php $text = 'abc'; echo ord($text);",
            "<?php $text = 'abc'; echo ord($text[0]);",
        );
    }

    #[test]
    fn leaves_a_variable_assigned_a_multi_digit_integer_untouched() {
        check(
            "<?php $number = 123; echo ord($number);",
            "<?php $number = 123; echo ord($number);",
        );
    }

    #[test]
    fn leaves_a_variable_assigned_a_single_character_untouched() {
        check(
            "<?php $text = 'a'; echo ord($text);",
            "<?php $text = 'a'; echo ord($text);",
        );
    }

    #[test]
    fn leaves_a_reassigned_variable_untouched() {
        check(
            "<?php function run($flag) { $text = 'abc'; if ($flag) { $text = ''; } return ord($text); }",
            "<?php function run($flag) { $text = 'abc'; if ($flag) { $text = ''; } return ord($text); }",
        );
    }

    #[test]
    fn leaves_a_file_level_variable_read_after_another_call_untouched() {
        check(
            "<?php $text = 'abc'; reset_text(); echo ord($text);",
            "<?php $text = 'abc'; reset_text(); echo ord($text);",
        );
    }

    #[test]
    fn leaves_a_parameter_untouched() {
        check(
            "<?php function run($text) { return ord($text); }",
            "<?php function run($text) { return ord($text); }",
        );
    }

    #[test]
    fn leaves_a_dim_fetch_untouched() {
        check("<?php echo ord($text[0]);", "<?php echo ord($text[0]);");
    }

    #[test]
    fn leaves_a_negative_literal_untouched() {
        check("<?php echo ord(-12);", "<?php echo ord(-12);");
    }

    #[test]
    fn leaves_a_call_without_argument_untouched() {
        check("<?php echo ord();", "<?php echo ord();");
    }

    #[test]
    fn leaves_a_method_call_untouched() {
        check("<?php echo $text->ord('abc');", "<?php echo $text->ord('abc');");
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php echo ord('abc');";
        assert_rule(&OrdSingleByte::with_version(Version::new(8, 4)), source, source);
    }
}
