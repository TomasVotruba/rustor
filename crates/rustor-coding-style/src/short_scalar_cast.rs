//! Rewrites a long scalar cast keyword to the short form PSR-12 mandates:
//! `(boolean)` to `(bool)`, `(integer)` to `(int)`, `(double)` and `(real)` to
//! `(float)`, and `(binary)` to `(string)`.

use php_parser::ast::{Arena, Node};
use php_parser::token::Token;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::tokens;

/// Shortens every long scalar cast keyword it finds.
pub struct ShortScalarCast;

impl Rule for ShortScalarCast {
    fn name(&self) -> &'static str {
        "short-scalar-cast"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            changed |= match node {
                Node::ExprCastBool(cast) => shorten_keyword(arena, &mut cast.cast_tkn, &["boolean"], "bool"),
                Node::ExprCastInt(cast) => shorten_keyword(arena, &mut cast.cast_tkn, &["integer"], "int"),
                Node::ExprCastDouble(cast) => shorten_keyword(arena, &mut cast.cast_tkn, &["double", "real"], "float"),
                Node::ExprCastString(cast) => shorten_keyword(arena, &mut cast.cast_tkn, &["binary"], "string"),
                _ => false,
            };
            true
        });
        changed
    }
}

/// Swaps the cast keyword for its short form when it is one of the long
/// spellings, compared case-insensitively, keeping the parentheses and the
/// spacing around it. Returns whether it swapped.
fn shorten_keyword<'a>(
    arena: &'a Arena,
    cast: &mut Option<&'a Token<'a>>,
    long_forms: &[&str],
    short_form: &str,
) -> bool {
    let Some(token) = *cast else {
        return false;
    };
    let value = token.bytes();
    let Some(start) = value.iter().position(u8::is_ascii_alphabetic) else {
        return false;
    };
    let end = value[start..]
        .iter()
        .position(|byte| !byte.is_ascii_alphabetic())
        .map_or(value.len(), |offset| start + offset);
    let keyword = value[start..end].to_ascii_lowercase();
    if !long_forms.iter().any(|form| form.as_bytes() == keyword) {
        return false;
    }
    let rebuilt = format!(
        "{}{short_form}{}",
        String::from_utf8_lossy(&value[..start]),
        String::from_utf8_lossy(&value[end..])
    );
    *cast = Some(tokens::with_value(arena, token, &rebuilt));
    true
}

#[cfg(test)]
mod tests {
    use super::ShortScalarCast;
    use rustor_base::testing::assert_rule;

    #[test]
    fn shortens_a_boolean_cast() {
        assert_rule(&ShortScalarCast, "<?php $a = (boolean) $b;", "<?php $a = (bool) $b;");
    }

    #[test]
    fn shortens_an_integer_cast() {
        assert_rule(&ShortScalarCast, "<?php $a = (integer) $b;", "<?php $a = (int) $b;");
    }

    #[test]
    fn shortens_a_mixed_case_boolean_cast_to_lower_case() {
        assert_rule(&ShortScalarCast, "<?php $a = (Boolean) $b;", "<?php $a = (bool) $b;");
    }

    #[test]
    fn keeps_inner_spacing_around_the_shortened_keyword() {
        assert_rule(&ShortScalarCast, "<?php $a = ( integer ) $b;", "<?php $a = ( int ) $b;");
    }

    #[test]
    fn leaves_an_already_short_cast_untouched() {
        assert_rule(&ShortScalarCast, "<?php $a = (int) $b;", "<?php $a = (int) $b;");
    }

    #[test]
    fn leaves_a_float_cast_untouched() {
        assert_rule(&ShortScalarCast, "<?php $a = (float) $b;", "<?php $a = (float) $b;");
    }
}
