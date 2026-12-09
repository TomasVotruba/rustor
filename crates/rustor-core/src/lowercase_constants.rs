//! Lowercases the PHP constants true, false and null, so TRUE, False and NULL
//! become true, false and null.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk;
use rustor_base::rule::internal::tokens;

/// Lowercases every true, false and null constant fetch.
pub struct LowercaseConstants;

impl Rule for LowercaseConstants {
    fn name(&self) -> &'static str {
        "lowercase-constants"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            let Node::ExprConstFetch(fetch) = node else {
                return true;
            };
            // a fully qualified \TRUE is a distinct symbol
            let Some(Node::Name(name)) = &mut fetch.r#const else {
                return true;
            };
            let Some([Node::NamePart(part)]) = name.parts.as_deref_mut() else {
                return true;
            };
            let lowercased = String::from_utf8_lossy(part.value.unwrap_or_default()).to_ascii_lowercase();
            if lowercased != "true" && lowercased != "false" && lowercased != "null" {
                return true;
            }
            if part.value.unwrap_or_default() == lowercased.as_bytes() {
                return true;
            }
            changed = true;
            let value: &'a str = arena.alloc_str(&lowercased);
            part.value = Some(value.as_bytes());
            if let Some(token) = part.string_tkn {
                part.string_tkn = Some(tokens::with_value(arena, token, &lowercased));
            }
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn lowercases_true() {
        assert_rule(
            &LowercaseConstants,
            r#"<?php $value = TRUE;"#,
            r#"<?php $value = true;"#,
        );
    }

    #[test]
    fn lowercases_false() {
        assert_rule(
            &LowercaseConstants,
            r#"<?php $value = False;"#,
            r#"<?php $value = false;"#,
        );
    }

    #[test]
    fn lowercases_null() {
        assert_rule(
            &LowercaseConstants,
            r#"<?php $value = NULL;"#,
            r#"<?php $value = null;"#,
        );
    }

    #[test]
    fn leaves_already_lowercase_untouched() {
        assert_rule(
            &LowercaseConstants,
            r#"<?php $value = true;"#,
            r#"<?php $value = true;"#,
        );
    }

    #[test]
    fn leaves_a_real_constant_untouched() {
        assert_rule(
            &LowercaseConstants,
            r#"<?php $value = PHP_INT_MAX;"#,
            r#"<?php $value = PHP_INT_MAX;"#,
        );
    }

    #[test]
    fn lowercases_inside_an_expression() {
        assert_rule(
            &LowercaseConstants,
            r#"<?php $x = TRUE ? 1 : 2;"#,
            r#"<?php $x = true ? 1 : 2;"#,
        );
    }
}
