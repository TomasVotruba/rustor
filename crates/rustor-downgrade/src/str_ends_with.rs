//! Downgrades `str_ends_with()`, which PHP 8.0 added, to the
//! `substr_compare($haystack, $needle, -strlen($needle)) === 0` check it replaced.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::{replace_expression, replace_with_parent, source};
use rustor_base::rule::internal::{funccall, sideeffect};

/// Replaces `str_ends_with()` with a `substr_compare()` comparison.
pub struct StrEndsWith;

impl Rule for StrEndsWith {
    fn name(&self) -> &'static str {
        "downgrade-str-ends-with"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["str_ends_with"]
    }

    /// Rewrites every `str_ends_with()` call, folding a negation into `!== 0`. The needle is read twice, so a
    /// needle with side effects is left alone.
    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        replace_with_parent(root, &mut |node, parent| {
            let (operator, expr) = match &*node {
                Node::ExprBooleanNot(negation) => ("!==", negation.expr.as_ref()?),
                _ => ("===", &*node),
            };
            let call = funccall::named(expr, "str_ends_with", 2)?;
            let [Node::Argument(haystack), Node::Argument(needle)] = call.args.as_deref()? else {
                return None;
            };
            let needle = needle.expr.as_ref()?;
            if !sideeffect::pure(Some(needle)) {
                return None;
            }
            let haystack = source(haystack.expr.as_ref()?);
            let needle = source(needle);
            let code = format!("substr_compare({haystack}, {needle}, -strlen({needle})) {operator} 0");
            let replaced = replace_expression(arena, &code, node, parent);
            changed |= replaced.is_some();
            replaced
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::StrEndsWith;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&StrEndsWith, Version::new(8, 0), source, expected);
    }

    #[test]
    fn rewrites_a_call() {
        check(
            "<?php str_ends_with($haystack, $needle);",
            "<?php substr_compare($haystack, $needle, -strlen($needle)) === 0;",
        );
    }

    #[test]
    fn folds_a_negation_into_a_not_identical_check() {
        check(
            "<?php ! str_ends_with($haystack, $needle);",
            "<?php substr_compare($haystack, $needle, -strlen($needle)) !== 0;",
        );
    }

    #[test]
    fn parenthesizes_the_check_under_a_negation_it_does_not_own() {
        check(
            "<?php $ok = !(str_ends_with($path, '.php'));",
            "<?php $ok = !(substr_compare($path, '.php', -strlen('.php')) === 0);",
        );
    }

    #[test]
    fn skips_a_needle_with_side_effects_which_would_run_twice() {
        check(
            "<?php str_ends_with($haystack, next($suffixes));",
            "<?php str_ends_with($haystack, next($suffixes));",
        );
    }

    #[test]
    fn skips_another_function() {
        check(
            "<?php str_starts_with($haystack, $needle);",
            "<?php str_starts_with($haystack, $needle);",
        );
    }
}
