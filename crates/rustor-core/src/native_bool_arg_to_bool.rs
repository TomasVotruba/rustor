//! Replaces a literal 0 or 1 passed to a native function's bool parameter with
//! false or true, so `print_r($value, 1)` reads `print_r($value, true)`. Only a
//! plain integer literal in a known bool position is touched.

use php_parser::ast::{Arena, ExprConstFetch, IntoNode, Name, Node, Vec};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil;
use rustor_base::rule::internal::nodewalk;
use rustor_base::rule::internal::{funccall, tokens};

/// Native functions with the zero-based positions of their bool parameters.
const BOOL_ARG_POSITIONS: [(&str, usize); 10] = [
    ("print_r", 1),
    ("var_export", 1),
    ("json_decode", 1),
    ("in_array", 2),
    ("array_search", 2),
    ("array_keys", 2),
    ("base64_decode", 1),
    ("mb_detect_encoding", 2),
    ("array_slice", 3),
    ("stream_set_blocking", 1),
];

/// Swaps a literal 0 or 1 for false or true in a native function's bool argument.
pub struct NativeBoolArgToBool;

impl Rule for NativeBoolArgToBool {
    fn name(&self) -> &'static str {
        "native-bool-arg-to-bool"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            let Node::ExprFunctionCall(call) = node else {
                return true;
            };
            let Some(part) = funccall::single_name_part(call.function.as_ref()) else {
                return true;
            };
            let name = nodeutil::text(part.value).to_lowercase();
            let Some(&(_, position)) = BOOL_ARG_POSITIONS.iter().find(|(function, _)| *function == name) else {
                return true;
            };
            let Some(Node::Argument(argument)) = call.args.as_mut().and_then(|args| args.get_mut(position)) else {
                return true;
            };
            if argument.name.is_some() || argument.variadic_tkn.is_some() {
                return true;
            }
            if let Some(replacement) = argument.expr.as_ref().and_then(|expr| bool_from_int(arena, expr)) {
                argument.expr = Some(replacement);
                changed = true;
            }
            true
        });
        changed
    }
}

/// The false or true constant a literal 0 or 1 becomes. A literal carrying a
/// comment is left alone.
fn bool_from_int<'a>(arena: &'a Arena, expr: &Node<'a>) -> Option<Node<'a>> {
    let Node::ScalarLnumber(number) = expr else {
        return None;
    };
    let trivia = number.number_tkn.and_then(|token| token.free_floating);
    if !tokens::whitespace_only(trivia) {
        return None;
    }
    let name = match parse_int(nodeutil::text(number.value))? {
        0 => "false",
        1 => "true",
        _ => return None,
    };
    let mut parts = Vec::new_in(arena);
    parts.push(nodeutil::name_part(arena, name, trivia));
    Some(
        ExprConstFetch {
            r#const: Some(
                Name {
                    parts: Some(parts),
                    ..Default::default()
                }
                .node(arena),
            ),
            ..Default::default()
        }
        .node(arena),
    )
}

/// Reads an integer like Go's `strconv.ParseInt(text, 0, 64)`: a `0x`, `0b`,
/// `0o` or bare `0` prefix picks the base.
fn parse_int(text: &str) -> Option<u64> {
    let lower = text.to_ascii_lowercase().replace('_', "");
    let (radix, digits) = if let Some(rest) = lower.strip_prefix("0x") {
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
    if digits.is_empty() || !digits.chars().all(|digit| digit.is_digit(radix)) {
        return None;
    }
    u64::from_str_radix(digits, radix).ok()
}

#[cfg(test)]
mod tests {
    use super::NativeBoolArgToBool;
    use rustor_base::testing::assert_rule;

    fn assert(source: &str, expected: &str) {
        assert_rule(&NativeBoolArgToBool, source, expected);
    }

    #[test]
    fn print_r_second_argument_1_becomes_true() {
        assert("<?php print_r($edv, 1);", "<?php print_r($edv, true);");
    }

    #[test]
    fn print_r_second_argument_0_becomes_false() {
        assert("<?php print_r($edv, 0);", "<?php print_r($edv, false);");
    }

    #[test]
    fn json_decode_second_argument_1_becomes_true() {
        assert(
            "<?php json_decode($result->getMyValue(), 1);",
            "<?php json_decode($result->getMyValue(), true);",
        );
    }

    #[test]
    fn var_export_second_argument_1_becomes_true() {
        assert("<?php var_export($data, 1);", "<?php var_export($data, true);");
    }

    #[test]
    fn in_array_third_strict_argument_1_becomes_true() {
        assert(
            "<?php in_array($needle, $haystack, 1);",
            "<?php in_array($needle, $haystack, true);",
        );
    }

    #[test]
    fn array_slice_fourth_argument_1_becomes_true() {
        assert(
            "<?php array_slice($array, 0, 2, 1);",
            "<?php array_slice($array, 0, 2, true);",
        );
    }

    #[test]
    fn keeps_spacing_of_a_call_written_without_spaces() {
        assert("<?php print_r($edv,1);", "<?php print_r($edv,true);");
    }

    #[test]
    fn rewrites_a_root_qualified_call() {
        assert("<?php \\print_r($edv, 1);", "<?php \\print_r($edv, true);");
    }

    #[test]
    fn rewrites_a_call_written_in_mixed_case() {
        assert("<?php Print_R($edv, 1);", "<?php Print_R($edv, true);");
    }

    #[test]
    fn leaves_a_non_bool_positional_argument_untouched() {
        assert("<?php print_r(1, $edv);", "<?php print_r(1, $edv);");
    }

    #[test]
    fn leaves_a_value_other_than_0_or_1_untouched() {
        assert(
            "<?php array_slice($array, 0, 2, 3);",
            "<?php array_slice($array, 0, 2, 3);",
        );
    }

    #[test]
    fn leaves_a_variable_argument_untouched() {
        assert("<?php print_r($edv, $return);", "<?php print_r($edv, $return);");
    }

    #[test]
    fn leaves_an_already_bool_argument_untouched() {
        assert("<?php print_r($edv, true);", "<?php print_r($edv, true);");
    }

    #[test]
    fn leaves_a_named_argument_untouched() {
        assert("<?php print_r($edv, return: 1);", "<?php print_r($edv, return: 1);");
    }

    #[test]
    fn leaves_a_commented_literal_untouched() {
        assert("<?php print_r($edv, /* on */ 1);", "<?php print_r($edv, /* on */ 1);");
    }

    #[test]
    fn leaves_an_unlisted_function_untouched() {
        assert("<?php substr($text, 1);", "<?php substr($text, 1);");
    }

    #[test]
    fn leaves_a_namespaced_call_untouched() {
        assert("<?php Some\\print_r($edv, 1);", "<?php Some\\print_r($edv, 1);");
    }

    #[test]
    fn leaves_a_method_call_of_the_same_name_untouched() {
        assert("<?php $this->print_r($edv, 1);", "<?php $this->print_r($edv, 1);");
    }
}
