//! Downgrades `str_starts_with()`, which PHP 8.0 added, to the
//! `strncmp($haystack, $needle, strlen($needle)) === 0` check it replaced.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::{replace_expression, replace_with_parent, source};
use rustor_base::rule::internal::{funccall, sideeffect};

/// Replaces `str_starts_with()` with a `strncmp()` comparison.
pub struct StrStartsWith;

impl Rule for StrStartsWith {
    fn name(&self) -> &'static str {
        "downgrade-str-starts-with"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["str_starts_with"]
    }

    /// Rewrites every `str_starts_with()` call, folding a negation into `!== 0`. The needle is read twice, so a
    /// needle with side effects is left alone.
    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        replace_with_parent(root, &mut |node, parent| {
            let (operator, expr) = match &*node {
                Node::ExprBooleanNot(negation) => ("!==", negation.expr.as_ref()?),
                _ => ("===", &*node),
            };
            let call = funccall::named(expr, "str_starts_with", 2)?;
            let [Node::Argument(haystack), Node::Argument(needle)] = call.args.as_deref()? else {
                return None;
            };
            let needle = needle.expr.as_ref()?;
            if !sideeffect::pure(Some(needle)) {
                return None;
            }
            let haystack = source(haystack.expr.as_ref()?);
            let needle = source(needle);
            let code = format!("strncmp({haystack}, {needle}, strlen({needle})) {operator} 0");
            let replacement = replace_expression(arena, &code, node, parent);
            changed |= replacement.is_some();
            replacement
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::StrStartsWith;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&StrStartsWith, Version::new(8, 0), source, expected);
    }

    #[test]
    fn rewrites_a_call() {
        check(
            "<?php str_starts_with($haystack, $needle);",
            "<?php strncmp($haystack, $needle, strlen($needle)) === 0;",
        );
    }

    #[test]
    fn folds_a_negation_into_a_not_identical_check() {
        check(
            "<?php return ! str_starts_with($haystack, $needle);",
            "<?php return strncmp($haystack, $needle, strlen($needle)) !== 0;",
        );
    }

    #[test]
    fn rewrites_a_root_qualified_call() {
        check(
            "<?php $ok = \\str_starts_with($path, '/api');",
            "<?php $ok = strncmp($path, '/api', strlen('/api')) === 0;",
        );
    }

    #[test]
    fn skips_a_needle_with_side_effects_which_would_run_twice() {
        check(
            "<?php str_starts_with($haystack, $this->prefix());",
            "<?php str_starts_with($haystack, $this->prefix());",
        );
    }

    #[test]
    fn skips_another_function() {
        check(
            "<?php str_ends_with($haystack, $needle);",
            "<?php str_ends_with($haystack, $needle);",
        );
    }
}
