//! Removes the trailing comma after the last variable of unset(), which PHP 7.3 allowed.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::remove_trailing_comma;
use rustor_base::rule::internal::nodewalk::inspect_mut;

/// Drops trailing commas from unset().
pub struct DowngradeTrailingCommasInUnset;

impl Rule for DowngradeTrailingCommasInUnset {
    fn name(&self) -> &'static str {
        "downgrade-trailing-commas-in-unset"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["unset"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtUnset(unset) = node
                && let Some(separators) = &mut unset.separator_tkns
            {
                let count = unset.vars.as_deref().map_or(0, <[Node<'_>]>::len);
                changed |= remove_trailing_comma(arena, separators, count, &mut unset.close_parenthesis_tkn);
            }
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeTrailingCommasInUnset;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradeTrailingCommasInUnset, Version::new(8, 4), source, expected);
    }

    #[test]
    fn removes_the_comma_on_one_line() {
        check("<?php unset($a, $b,);", "<?php unset($a, $b);");
    }

    #[test]
    fn removes_the_comma_on_its_own_line() {
        check(
            "<?php unset(\n    $c,\n    $d,\n);",
            "<?php unset(\n    $c,\n    $d\n);",
        );
    }

    #[test]
    fn leaves_an_unset_without_a_trailing_comma_alone() {
        check("<?php unset($a, $b);", "<?php unset($a, $b);");
    }
}
