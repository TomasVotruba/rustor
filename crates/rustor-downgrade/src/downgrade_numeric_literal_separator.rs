//! Removes the `_` separators PHP 7.4 allows in number literals.

use php_parser::ast::{Arena, Node};
use php_parser::token::Token;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::tokens;

/// Strips `_` from number literals.
#[derive(Default)]
pub struct DowngradeNumericLiteralSeparator;

impl Rule for DowngradeNumericLiteralSeparator {
    fn name(&self) -> &'static str {
        "downgrade-numeric-literal-separator"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["_"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            match node {
                Node::ScalarLnumber(literal) => {
                    literal.value = strip_separators(arena, &mut literal.number_tkn, literal.value, &mut changed);
                }
                Node::ScalarDnumber(literal) => {
                    literal.value = strip_separators(arena, &mut literal.number_tkn, literal.value, &mut changed);
                }
                _ => {}
            }
            true
        });
        changed
    }
}

/// Drops `_` from the literal's token and returns its value without them, marking `changed` when it drops any.
fn strip_separators<'a>(
    arena: &'a Arena,
    number_token: &mut Option<&'a Token<'a>>,
    value: Option<&'a [u8]>,
    changed: &mut bool,
) -> Option<&'a [u8]> {
    if let Some(token) = *number_token
        && text(token.value).contains('_')
    {
        *changed = true;
        *number_token = Some(tokens::with_value(arena, token, &text(token.value).replace('_', "")));
    }
    let value = value?;
    if !value.contains(&b'_') {
        return Some(value);
    }
    *changed = true;
    let stripped: std::vec::Vec<u8> = value.iter().copied().filter(|&byte| byte != b'_').collect();
    Some(arena.alloc_slice_copy(&stripped))
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeNumericLiteralSeparator;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradeNumericLiteralSeparator, Version::new(8, 4), source, expected);
    }

    #[test]
    fn strips_an_integer() {
        check(
            "<?php $int = 1_000; $negative = -1_000;",
            "<?php $int = 1000; $negative = -1000;",
        );
    }

    #[test]
    fn strips_a_float() {
        check("<?php $float = 1_000_500.001;", "<?php $float = 1000500.001;");
    }

    #[test]
    fn strips_a_hexadecimal_and_a_binary_integer() {
        check(
            "<?php $hex = 0xFF_EC; $binary = 0b0101_1111;",
            "<?php $hex = 0xFFEC; $binary = 0b01011111;",
        );
    }

    #[test]
    fn leaves_literals_without_separators_untouched() {
        let source = "<?php $max = 1.7976931348623157E+308; $octal = 0123; $one = 1.0;";
        check(source, source);
    }
}
