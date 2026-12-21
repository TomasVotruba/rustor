//! Rewrites the `money_format('%i', $amount)` call PHP 8.0 removed into the
//! equivalent `number_format()` call printing the same C-locale string,
//! rounding the value through `round(..., 2, PHP_ROUND_HALF_ODD)` first.
//! Applies only to the literal `'%i'` format with no monetary `setlocale()`
//! in the file.

use php_parser::ast::{
    Arena, Argument, ExprConstFetch, ExprFunctionCall, IntoNode, Name, Node, ScalarLnumber, ScalarString, Vec,
};
use php_parser::token::{Token, TokenId};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{name_part, text};
use rustor_base::rule::internal::nodewalk::{comment_text, inspect, leading_token, replace, set_leading_trivia};
use rustor_base::rule::internal::{funccall, tokens};

/// Replaces a `money_format('%i', ...)` call with `number_format()`.
#[derive(Default)]
pub struct MoneyFormatToNumberFormat {
    pub php_version: Option<Version>,
}

impl MoneyFormatToNumberFormat {
    pub fn new(php_version: Option<Version>) -> Self {
        MoneyFormatToNumberFormat { php_version }
    }
}

impl Rule for MoneyFormatToNumberFormat {
    fn name(&self) -> &'static str {
        "money-format-to-number-format"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["money_format"]
    }

    /// A file that sets a monetary locale is left untouched: its `%i` prints
    /// something the replacement cannot spell.
    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 0)))
        {
            return false;
        }
        if sets_monetary_locale(root) {
            return false;
        }
        let mut changed = false;
        replace(root, &mut |node| {
            if is_convertible(node)
                && let Node::ExprFunctionCall(call) = node
            {
                as_number_format(context.arena, call);
                changed = true;
            }
            None
        });
        changed
    }
}

fn is_convertible(node: &Node<'_>) -> bool {
    let Some(call) = funccall::named(node, "money_format", 2) else {
        return false;
    };
    let [format, Node::Argument(value)] = call.args.as_deref().unwrap_or_default() else {
        return false;
    };
    let Node::Argument(format_argument) = format else {
        return false;
    };
    let (Some(format_expr), Some(value_expr)) = (&format_argument.expr, &value.expr) else {
        return false;
    };
    is_international_format(format_expr) && !drops_comment(call, format, value_expr)
}

/// Rewrites the call in place into `number_format(round(...), 2, '.', '')`.
fn as_number_format<'a>(arena: &'a Arena, call: &mut ExprFunctionCall<'a>) {
    let mut expressions = funccall::take_argument_expressions(call);
    let (Some(mut value), Some(format)) = (expressions.pop(), expressions.pop()) else {
        return;
    };
    // the value moves from second argument to first, so it takes over what
    // stood ahead of the format it replaces
    funccall::adopt_leading_trivia(arena, &mut value, &format);

    let mut arguments = Vec::new_in(arena);
    let mut separators = Vec::new_in(arena);
    let expressions = [
        rounded_half_odd(arena, value),
        spaced_number(arena, "2"),
        spaced_string(arena, "'.'"),
        spaced_string(arena, "''"),
    ];
    for (index, expr) in expressions.into_iter().enumerate() {
        if index > 0 {
            separators.push(tokens::char_token(arena, b','));
        }
        arguments.push(
            Argument {
                expr: Some(expr),
                ..Default::default()
            }
            .node(arena),
        );
    }
    call.args = Some(arguments);
    call.separator_tkns = Some(separators);
    funccall::rename(arena, call, "number_format");
}

/// Whether an expression is the `%i` format spelled out as a plain string
/// literal, in either quoting style.
fn is_international_format(expr: &Node<'_>) -> bool {
    let Node::ScalarString(literal) = expr else {
        return false;
    };
    if literal.minus_tkn.is_some() {
        return false;
    }
    let raw = match literal.string_tkn {
        Some(token) => text(token.value),
        None => text(literal.value),
    };
    raw == "'%i'" || raw == "\"%i\""
}

/// Wraps an expression in `round($value, 2, PHP_ROUND_HALF_ODD)`, handing the
/// new call the expression's leading trivia.
fn rounded_half_odd<'a>(arena: &'a Arena, mut expr: Node<'a>) -> Node<'a> {
    let trivia = leading_token(&expr).and_then(|leading| leading.free_floating);
    set_leading_trivia(arena, &mut expr, None);
    let mut parts = Vec::new_in(arena);
    parts.push(name_part(arena, "PHP_ROUND_HALF_ODD", None));
    let constant = ExprConstFetch {
        r#const: Some(
            Name {
                parts: Some(parts),
                ..Default::default()
            }
            .node(arena),
        ),
        ..Default::default()
    }
    .node(arena);
    let mut call = funccall::new(arena, "round", vec![expr, spaced_number(arena, "2"), constant]);
    set_leading_trivia(arena, &mut call, trivia);
    call
}

/// An integer literal preceded by a space.
fn spaced_number<'a>(arena: &'a Arena, value: &str) -> Node<'a> {
    let token = spaced_token(arena, TokenId::T_LNUMBER, value);
    ScalarLnumber {
        number_tkn: Some(token),
        value: token.value,
        ..Default::default()
    }
    .node(arena)
}

/// A string literal, quotes included, preceded by a space.
fn spaced_string<'a>(arena: &'a Arena, value: &str) -> Node<'a> {
    let token = spaced_token(arena, TokenId::T_CONSTANT_ENCAPSED_STRING, value);
    ScalarString {
        string_tkn: Some(token),
        value: token.value,
        ..Default::default()
    }
    .node(arena)
}

fn spaced_token<'a>(arena: &'a Arena, id: TokenId, value: &str) -> &'a Token<'a> {
    tokens::with_trivia(arena, tokens::token(arena, id, value), tokens::whitespace(arena, " "))
}

/// Whether the rewrite would delete a comment: one off the format argument,
/// the old commas, or ahead of the value.
fn drops_comment(call: &ExprFunctionCall<'_>, format: &Node<'_>, value: &Node<'_>) -> bool {
    !comment_text(format).is_empty()
        || call
            .separator_tkns
            .iter()
            .flatten()
            .any(|separator| carries_comment(Some(separator)))
        || carries_comment(leading_token(value))
}

/// Whether a comment is written ahead of a token.
fn carries_comment(carrier: Option<&Token<'_>>) -> bool {
    carrier
        .and_then(|carrier| carrier.free_floating)
        .unwrap_or_default()
        .iter()
        .any(|item| item.id == TokenId::T_COMMENT || item.id == TokenId::T_DOC_COMMENT)
}

/// Whether the file leaves the C locale the rewrite assumes: a `setlocale()`
/// naming `LC_MONETARY` or `LC_ALL`, or a category the rule cannot read.
fn sets_monetary_locale(root: &Node<'_>) -> bool {
    let mut found = false;
    inspect(root, &mut |node| {
        if let Node::ExprFunctionCall(call) = node
            && funccall::single_name_part(call.function.as_ref())
                .is_some_and(|part| text(part.value).eq_ignore_ascii_case("setlocale"))
        {
            found |= match first_argument(call) {
                Some(expr @ Node::ExprConstFetch(_)) => {
                    funccall::is_constant(expr, "LC_MONETARY") || funccall::is_constant(expr, "LC_ALL")
                }
                _ => true,
            };
        }
        true
    });
    found
}

/// The first plain positional argument of a call.
fn first_argument<'t, 'a>(call: &'t ExprFunctionCall<'a>) -> Option<&'t Node<'a>> {
    let Node::Argument(argument) = call.args.as_deref()?.first()? else {
        return None;
    };
    if argument.name.is_some() || argument.variadic_tkn.is_some() {
        return None;
    }
    argument.expr.as_ref()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{apply_and_print, assert_rule};

    fn check(source: &str, expected: &str) {
        assert_rule(&MoneyFormatToNumberFormat::default(), source, expected);
    }

    fn unchanged(source: &str) {
        check(source, source);
    }

    #[test]
    fn rewrites_a_single_quoted_format() {
        check(
            "<?php $total = money_format('%i', $amount);",
            "<?php $total = number_format(round($amount, 2, PHP_ROUND_HALF_ODD), 2, '.', '');",
        );
    }

    #[test]
    fn rewrites_a_double_quoted_format() {
        check(
            "<?php $total = money_format(\"%i\", $amount);",
            "<?php $total = number_format(round($amount, 2, PHP_ROUND_HALF_ODD), 2, '.', '');",
        );
    }

    #[test]
    fn rewrites_a_call_written_in_any_casing() {
        check(
            "<?php $total = MONEY_FORMAT('%i', $amount);",
            "<?php $total = number_format(round($amount, 2, PHP_ROUND_HALF_ODD), 2, '.', '');",
        );
    }

    #[test]
    fn rewrites_a_root_qualified_call() {
        check(
            "<?php $total = \\money_format('%i', $amount);",
            "<?php $total = \\number_format(round($amount, 2, PHP_ROUND_HALF_ODD), 2, '.', '');",
        );
    }

    #[test]
    fn rewrites_a_returned_call() {
        check(
            "<?php function total($amount) { return money_format('%i', $amount); }",
            "<?php function total($amount) { return number_format(round($amount, 2, PHP_ROUND_HALF_ODD), 2, '.', ''); }",
        );
    }

    #[test]
    fn rewrites_a_call_whose_value_is_an_expression() {
        check(
            "<?php $total = money_format('%i', $order->total() * 2);",
            "<?php $total = number_format(round($order->total() * 2, 2, PHP_ROUND_HALF_ODD), 2, '.', '');",
        );
    }

    #[test]
    fn rewrites_a_call_nested_in_another_call() {
        check(
            "<?php $total = money_format('%i', money_format('%i', $amount));",
            "<?php $total = number_format(round(number_format(round($amount, 2, PHP_ROUND_HALF_ODD), 2, '.', ''), 2, PHP_ROUND_HALF_ODD), 2, '.', '');",
        );
    }

    #[test]
    fn keeps_the_indentation_of_a_call_written_across_lines() {
        check(
            "<?php\n$total = money_format(\n    '%i',\n    $amount\n);",
            "<?php\n$total = number_format(\n    round($amount, 2, PHP_ROUND_HALF_ODD), 2, '.', ''\n);",
        );
    }

    #[test]
    fn rewrites_when_the_file_sets_a_locale_that_is_not_the_monetary_one() {
        check(
            "<?php setlocale(LC_TIME, 'en_US'); $total = money_format('%i', $amount);",
            "<?php setlocale(LC_TIME, 'en_US'); $total = number_format(round($amount, 2, PHP_ROUND_HALF_ODD), 2, '.', '');",
        );
    }

    #[test]
    fn leaves_a_format_held_in_a_variable() {
        unchanged("<?php $total = money_format($format, $amount);");
    }

    #[test]
    fn leaves_a_format_built_by_concatenation() {
        unchanged("<?php $total = money_format('%' . 'i', $amount);");
    }

    #[test]
    fn leaves_another_conversion() {
        unchanged("<?php $total = money_format('%.2n', $amount);");
    }

    #[test]
    fn leaves_a_padded_conversion() {
        unchanged("<?php $total = money_format('%14#8.2i', $amount);");
    }

    #[test]
    fn leaves_an_interpolated_format() {
        unchanged("<?php $total = money_format(\"%{$conversion}\", $amount);");
    }

    #[test]
    fn leaves_a_call_missing_its_value() {
        unchanged("<?php $total = money_format('%i');");
    }

    #[test]
    fn leaves_a_call_carrying_a_third_argument() {
        unchanged("<?php $total = money_format('%i', $amount, $extra);");
    }

    #[test]
    fn leaves_named_arguments() {
        unchanged("<?php $total = money_format(format: '%i', number: $amount);");
    }

    #[test]
    fn leaves_a_spread_argument() {
        unchanged("<?php $total = money_format('%i', ...$rest);");
    }

    #[test]
    fn leaves_a_namespaced_function_of_the_same_name() {
        unchanged("<?php $total = Legacy\\money_format('%i', $amount);");
    }

    #[test]
    fn leaves_a_comment_written_ahead_of_the_format() {
        unchanged("<?php $total = money_format(/* international */ '%i', $amount);");
    }

    #[test]
    fn leaves_a_comment_written_between_the_arguments() {
        unchanged("<?php $total = money_format('%i' /* international */, $amount);");
    }

    #[test]
    fn leaves_a_comment_written_ahead_of_the_value() {
        unchanged("<?php $total = money_format('%i', /* net */ $amount);");
    }

    #[test]
    fn leaves_a_file_that_sets_the_monetary_locale() {
        unchanged("<?php setlocale(LC_MONETARY, 'en_US'); $total = money_format('%i', $amount);");
    }

    #[test]
    fn leaves_a_file_that_sets_every_locale_category() {
        unchanged("<?php setlocale(LC_ALL, 'en_US'); $total = money_format('%i', $amount);");
    }

    #[test]
    fn leaves_a_file_whose_locale_category_cannot_be_read() {
        unchanged("<?php setlocale($category, 'en_US'); $total = money_format('%i', $amount);");
    }

    #[test]
    fn leaves_another_function_of_a_similar_name() {
        unchanged("<?php $total = money_formatter('%i', $amount);");
    }

    #[test]
    fn skips_before_php80() {
        let source = "<?php $total = money_format('%i', $amount);";
        assert_rule(
            &MoneyFormatToNumberFormat::new(Some(Version::new(7, 4))),
            source,
            source,
        );
    }

    #[test]
    fn prints_parsable_code() {
        let sources = [
            "<?php $total = money_format('%i', $amount);",
            "<?php $total = money_format('%i', money_format('%i', $amount));",
            "<?php $total = \\money_format('%i', $order->total() * 2);",
            "<?php\n$total = money_format(\n    '%i',\n    $amount\n);",
        ];
        for source in sources {
            let rewritten = apply_and_print(&MoneyFormatToNumberFormat::default(), source);
            let arena = php_parser::ast::Arena::new();
            let config = php_parser::Config {
                version: Some(Version::new(8, 0)),
            };
            let result = php_parser::parse(&arena, rewritten.as_bytes(), config).expect("supported version");
            assert!(
                result.errors.is_empty(),
                "the rewritten source does not parse: {rewritten}"
            );
        }
    }
}
