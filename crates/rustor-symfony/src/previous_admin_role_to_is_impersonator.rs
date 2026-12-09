//! Replaces the "ROLE_PREVIOUS_ADMIN" role Symfony 5.1 deprecated with the "IS_IMPERSONATOR" attribute.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::phpstring;
use rustor_base::rule::internal::tokens;

/// Rewrites every 'ROLE_PREVIOUS_ADMIN' string literal to 'IS_IMPERSONATOR', keeping its quotes.
pub struct PreviousAdminRoleToIsImpersonator;

impl Rule for PreviousAdminRoleToIsImpersonator {
    fn name(&self) -> &'static str {
        "previous-admin-role-to-is-impersonator"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::ScalarString(literal) = node else {
                return true;
            };
            let Some(token) = literal.string_tkn else {
                return true;
            };
            let Some((value, quote)) = phpstring::decode(literal.value.unwrap_or_default()) else {
                return true;
            };
            if value != b"ROLE_PREVIOUS_ADMIN" {
                return true;
            }
            let quote = char::from(quote);
            let replaced = format!("{quote}IS_IMPERSONATOR{quote}");
            literal.value = Some(arena.alloc_str(&replaced).as_bytes());
            literal.string_tkn = Some(tokens::with_value(arena, token, &replaced));
            changed = true;
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::PreviousAdminRoleToIsImpersonator;
    use rustor_base::testing::assert_rule;

    #[test]
    fn renames_the_role() {
        assert_rule(
            &PreviousAdminRoleToIsImpersonator,
            "<?php
$granted = $this->isGranted('ROLE_PREVIOUS_ADMIN') || $this->isGranted(\"ROLE_PREVIOUS_ADMIN\");",
            "<?php
$granted = $this->isGranted('IS_IMPERSONATOR') || $this->isGranted(\"IS_IMPERSONATOR\");",
        );
    }

    #[test]
    fn leaves_other_roles_untouched() {
        let source = "<?php
$granted = $this->isGranted('ROLE_ADMIN') || $this->isGranted('ROLE_PREVIOUS_ADMIN_EXTRA');";
        assert_rule(&PreviousAdminRoleToIsImpersonator, source, source);
    }
}
