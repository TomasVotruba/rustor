//! Wraps an out-of-range integer literal passed to `chr()` in `% 256` (plus 256 when negative), since PHP
//! 8.5 deprecates codepoints outside 0-255. A variable provably holding such a literal is wrapped too.

use std::collections::HashMap;

use php_parser::ast::{Arena, ExprBinaryMod, ExprBinaryPlus, IntoNode, Node, ScalarLnumber};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::literalvariable;
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk;
use rustor_base::rule::internal::tokens;

/// Rewrites `chr(300)` to `chr(300 % 256)` and `chr(-1)` to `chr(-1 % 256 + 256)`.
///
/// chr() keeps only the low byte of its argument, which equals that of its remainder by 256 brought into
/// 0-255, so the result is the same.
#[derive(Default)]
pub struct ChrArgModulo {
    pub php_version: Option<Version>,
}

impl ChrArgModulo {
    pub fn new(php_version: Option<Version>) -> Self {
        ChrArgModulo { php_version }
    }
}

impl Rule for ChrArgModulo {
    fn name(&self) -> &'static str {
        "chr-arg-modulo"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["chr"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 5)))
        {
            return false;
        }
        let known_variables: HashMap<usize, i64> = literalvariable::arguments(root, "chr", 1, 0, &is_out_of_range)
            .into_iter()
            .filter_map(|(address, literal)| Some((address, integer_value(literal)?)))
            .collect();
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            if funccall::named(node, "chr", 1).is_none() {
                return true;
            }
            let Node::ExprFunctionCall(call) = node else {
                return true;
            };
            let Some([Node::Argument(argument)]) = call.args.as_deref_mut() else {
                return true;
            };
            let value = match argument.expr.as_ref() {
                Some(expr) if is_out_of_range(expr) => integer_value(expr),
                Some(Node::ExprVariable(variable)) => known_variables.get(&literalvariable::address(variable)).copied(),
                _ => None,
            };
            if let Some(value) = value
                && let Some(expr) = argument.expr.take()
            {
                argument.expr = Some(wrap(arena, expr, value));
                changed = true;
            }
            true
        });
        changed
    }
}

/// Whether the expression is an integer literal outside 0-255.
fn is_out_of_range(expr: &Node<'_>) -> bool {
    integer_value(expr).is_some_and(|value| !(0..=255).contains(&value))
}

/// Reads an integer literal, negated by a leading minus.
fn integer_value(expr: &Node<'_>) -> Option<i64> {
    let (sign, expr) = match expr {
        Node::ExprUnaryMinus(minus) => (-1, minus.expr.as_ref()?),
        _ => (1, expr),
    };
    let Node::ScalarLnumber(number) = expr else {
        return None;
    };
    parse_int(&text(number.value).replace('_', "")).map(|value| sign * value)
}

/// Parses an int literal as Go's strconv.ParseInt with base 0: `0x`, `0o`, `0b` and a leading `0` pick the
/// base.
fn parse_int(literal: &str) -> Option<i64> {
    let lowered = literal.to_ascii_lowercase();
    let (digits, radix) = if let Some(rest) = lowered.strip_prefix("0x") {
        (rest, 16)
    } else if let Some(rest) = lowered.strip_prefix("0o") {
        (rest, 8)
    } else if let Some(rest) = lowered.strip_prefix("0b") {
        (rest, 2)
    } else if lowered.len() > 1 && lowered.starts_with('0') {
        (&lowered[1..], 8)
    } else {
        (lowered.as_str(), 10)
    };
    if digits.is_empty() || digits.starts_with(['+', '-']) {
        return None;
    }
    i64::from_str_radix(digits, radix).ok()
}

/// Wraps the expression in `% 256`, adding 256 back when the literal it holds is negative, as the remainder
/// keeps the sign of the dividend.
fn wrap<'a>(arena: &'a Arena, expr: Node<'a>, value: i64) -> Node<'a> {
    let space = tokens::whitespace(arena, " ");
    let wrapped = ExprBinaryMod {
        left: Some(expr),
        op_tkn: Some(tokens::with_trivia(arena, tokens::char_token(arena, b'%'), space)),
        right: Some(number_256(arena)),
        ..Default::default()
    }
    .node(arena);
    if value % 256 >= 0 {
        return wrapped;
    }
    ExprBinaryPlus {
        left: Some(wrapped),
        op_tkn: Some(tokens::with_trivia(arena, tokens::char_token(arena, b'+'), space)),
        right: Some(number_256(arena)),
        ..Default::default()
    }
    .node(arena)
}

fn number_256(arena: &Arena) -> Node<'_> {
    let token = tokens::with_trivia(
        arena,
        tokens::token(arena, TokenId::T_LNUMBER, "256"),
        tokens::whitespace(arena, " "),
    );
    ScalarLnumber {
        number_tkn: Some(token),
        value: token.value,
        ..Default::default()
    }
    .node(arena)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&ChrArgModulo::default(), source, expected);
    }

    #[test]
    fn wraps_an_out_of_range_literal() {
        check("<?php echo chr(300);", "<?php echo chr(300 % 256);");
    }

    #[test]
    fn wraps_256() {
        check("<?php echo chr(256);", "<?php echo chr(256 % 256);");
    }

    #[test]
    fn wraps_a_root_qualified_call() {
        check("<?php echo \\chr(1_000);", "<?php echo \\chr(1_000 % 256);");
    }

    #[test]
    fn wraps_a_hexadecimal_literal() {
        check("<?php echo chr(0x1FF);", "<?php echo chr(0x1FF % 256);");
    }

    #[test]
    fn keeps_the_spacing_around_the_argument() {
        check("<?php echo chr(\n    300\n);", "<?php echo chr(\n    300 % 256\n);");
    }

    #[test]
    fn leaves_an_in_range_literal_untouched() {
        check("<?php echo chr(44);", "<?php echo chr(44);");
    }

    #[test]
    fn leaves_255_untouched() {
        check("<?php echo chr(255);", "<?php echo chr(255);");
    }

    #[test]
    fn wraps_a_variable_assigned_an_out_of_range_literal() {
        check(
            "<?php $code = 400; echo chr($code);",
            "<?php $code = 400; echo chr($code % 256);",
        );
    }

    #[test]
    fn wraps_a_local_variable_read_after_another_call() {
        check(
            "<?php function run() { $code = 400; log(); return chr($code); }",
            "<?php function run() { $code = 400; log(); return chr($code % 256); }",
        );
    }

    #[test]
    fn leaves_a_file_level_variable_read_after_another_call_untouched() {
        let source = "<?php $code = 400; log(); echo chr($code);";
        check(source, source);
    }

    #[test]
    fn leaves_a_variable_assigned_an_in_range_literal_untouched() {
        let source = "<?php $code = 40; echo chr($code);";
        check(source, source);
    }

    #[test]
    fn leaves_a_reassigned_variable_untouched() {
        let source = "<?php function run($flag) { $code = 400; if ($flag) { $code = 40; } return chr($code); }";
        check(source, source);
    }

    #[test]
    fn leaves_a_variable_read_elsewhere_untouched() {
        let source = "<?php function run() { $code = 400; $copy = &$code; return chr($code); }";
        check(source, source);
    }

    #[test]
    fn leaves_a_variable_read_before_its_assignment_untouched() {
        let source = "<?php function run() { echo chr($code); $code = 400; }";
        check(source, source);
    }

    #[test]
    fn leaves_a_variable_in_a_scope_with_a_variable_variable_untouched() {
        let source = "<?php function run($name) { $code = 400; $$name = 1; return chr($code); }";
        check(source, source);
    }

    #[test]
    fn leaves_an_existing_modulo_untouched() {
        check("<?php echo chr(300 % 256);", "<?php echo chr(300 % 256);");
    }

    #[test]
    fn wraps_a_negative_literal_and_adds_256_back() {
        check("<?php echo chr(-5);", "<?php echo chr(-5 % 256 + 256);");
    }

    #[test]
    fn wraps_a_negative_multiple_of_256_without_adding_256() {
        check("<?php echo chr(-256);", "<?php echo chr(-256 % 256);");
    }

    #[test]
    fn wraps_a_variable_assigned_a_negative_literal() {
        check(
            "<?php\nfunction run()\n{\n    $code = -1;\n    echo chr($code);\n}",
            "<?php\nfunction run()\n{\n    $code = -1;\n    echo chr($code % 256 + 256);\n}",
        );
    }

    #[test]
    fn leaves_a_named_argument_untouched() {
        check("<?php echo chr(codepoint: 300);", "<?php echo chr(codepoint: 300);");
    }

    #[test]
    fn leaves_a_namespaced_function_untouched() {
        check("<?php echo Text\\chr(300);", "<?php echo Text\\chr(300);");
    }

    #[test]
    fn leaves_a_method_call_untouched() {
        check("<?php echo $text->chr(300);", "<?php echo $text->chr(300);");
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php echo chr(300);";
        assert_rule(&ChrArgModulo::new(Some(Version::new(8, 4))), source, source);
    }
}
