//! Lowercases every PHP cast operator, so `(Int)`, `(BOOL)` or `(Array)` become
//! `(int)`, `(bool)` and `(array)`. Parens, spacing and trivia are left intact.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk;
use rustor_base::rule::internal::tokens;

/// Lowercases every PHP cast operator it finds.
pub struct LowercaseCast;

impl Rule for LowercaseCast {
    fn name(&self) -> &'static str {
        "lowercase-cast"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            let cast_tkn = match node {
                Node::ExprCastArray(cast) => &mut cast.cast_tkn,
                Node::ExprCastBool(cast) => &mut cast.cast_tkn,
                Node::ExprCastDouble(cast) => &mut cast.cast_tkn,
                Node::ExprCastInt(cast) => &mut cast.cast_tkn,
                Node::ExprCastObject(cast) => &mut cast.cast_tkn,
                Node::ExprCastString(cast) => &mut cast.cast_tkn,
                Node::ExprCastUnset(cast) => &mut cast.cast_tkn,
                _ => return true,
            };
            if let Some(token) = *cast_tkn {
                let value = token.value.unwrap_or_default();
                if value.iter().any(u8::is_ascii_uppercase) {
                    let lowered = String::from_utf8_lossy(value).to_ascii_lowercase();
                    *cast_tkn = Some(tokens::with_value(arena, token, &lowered));
                    changed = true;
                }
            }
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::LowercaseCast;
    use rustor_base::testing::assert_rule;

    #[test]
    fn lowercases_a_mixed_case_int_cast() {
        assert_rule(&LowercaseCast, "<?php $a = (Int) $b;", "<?php $a = (int) $b;");
    }

    #[test]
    fn lowercases_an_upper_case_bool_cast() {
        assert_rule(&LowercaseCast, "<?php $a = (BOOL) $x;", "<?php $a = (bool) $x;");
    }

    #[test]
    fn lowercases_a_mixed_case_array_cast() {
        assert_rule(&LowercaseCast, "<?php $a = (Array) $b;", "<?php $a = (array) $b;");
    }

    #[test]
    fn lowercases_a_mixed_case_object_cast() {
        assert_rule(&LowercaseCast, "<?php $a = (Object) $b;", "<?php $a = (object) $b;");
    }

    #[test]
    fn lowercases_an_upper_case_string_cast() {
        assert_rule(&LowercaseCast, "<?php $a = (STRING) $b;", "<?php $a = (string) $b;");
    }

    #[test]
    fn leaves_an_already_lower_case_cast_untouched() {
        assert_rule(&LowercaseCast, "<?php $a = (int) $b;", "<?php $a = (int) $b;");
    }
}
