//! Adds the thousands separator `','` to a `number_format()` call passing the decimal separator alone, as PHP
//! before 8.0 requires both.

use php_parser::ast::{Argument, IntoNode, Node, ScalarString, Vec};
use php_parser::token::TokenId;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall::named;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::tokens;

/// Appends the default thousands separator to a three-argument call.
#[derive(Default)]
pub struct DowngradeNumberFormatNoFourthArg;

impl Rule for DowngradeNumberFormatNoFourthArg {
    fn name(&self) -> &'static str {
        "downgrade-number-format-no-fourth-arg"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["number_format"]
    }

    /// Appends `','` to every `number_format()` call with three positional arguments.
    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if named(node, "number_format", 3).is_none() {
                return true;
            }
            let Node::ExprFunctionCall(call) = node else {
                return true;
            };
            let string = tokens::token(arena, TokenId::T_CONSTANT_ENCAPSED_STRING, "','");
            let string = tokens::with_trivia(arena, string, tokens::whitespace(arena, " "));
            let separator = Argument {
                expr: Some(
                    ScalarString {
                        string_tkn: Some(string),
                        value: string.value,
                        ..Default::default()
                    }
                    .node(arena),
                ),
                ..Default::default()
            }
            .node(arena);
            // a trailing comma already present comes to separate the new argument, and the appended one trails it
            // instead
            call.args.get_or_insert_with(|| Vec::new_in(arena)).push(separator);
            call.separator_tkns
                .get_or_insert_with(|| Vec::new_in(arena))
                .push(tokens::char_token(arena, b','));
            changed = true;
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeNumberFormatNoFourthArg;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradeNumberFormatNoFourthArg, Version::new(8, 0), source, expected);
    }

    #[test]
    fn appends_the_default_thousands_separator() {
        check(
            "<?php return number_format(1000, 2, ',');",
            "<?php return number_format(1000, 2, ',', ',');",
        );
    }

    #[test]
    fn keeps_a_trailing_comma_last() {
        check(
            "<?php return number_format($value, 2, ',',);",
            "<?php return number_format($value, 2, ',', ',',);",
        );
    }

    #[test]
    fn skips_a_call_with_the_fourth_argument() {
        let source = "<?php return number_format($data, 2, ',', '.');";
        check(source, source);
    }

    #[test]
    fn skips_a_call_without_the_third_argument() {
        let source = "<?php return number_format($data, 2);";
        check(source, source);
    }

    #[test]
    fn skips_named_arguments() {
        let source = "<?php return number_format(num: $data, decimals: 2, decimal_separator: ',');";
        check(source, source);
    }
}
