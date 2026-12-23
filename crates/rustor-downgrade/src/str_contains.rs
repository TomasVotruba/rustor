//! Downgrades `str_contains()`, which PHP 8.0 added, to the `strpos() !== false` check it replaced.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::{replace_expression, replace_with_parent, source};
use rustor_base::rule::internal::funccall;

/// Replaces `str_contains()` with `strpos() !== false`.
pub struct StrContains;

impl Rule for StrContains {
    fn name(&self) -> &'static str {
        "downgrade-str-contains"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["str_contains"]
    }

    /// Rewrites every `str_contains()` call, folding a negation into `=== false`.
    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        replace_with_parent(root, &mut |node, parent| {
            let (operator, expr) = match &*node {
                Node::ExprBooleanNot(negation) => ("===", negation.expr.as_ref()?),
                _ => ("!==", &*node),
            };
            let call = funccall::named(expr, "str_contains", 2)?;
            let [Node::Argument(haystack), Node::Argument(needle)] = call.args.as_deref()? else {
                return None;
            };
            let haystack = source(haystack.expr.as_ref()?);
            let needle = source(needle.expr.as_ref()?);
            let code = format!("strpos({haystack}, {needle}) {operator} false");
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

    use super::StrContains;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&StrContains, Version::new(8, 0), source, expected);
    }

    #[test]
    fn rewrites_a_call() {
        check("<?php str_contains('abc', 'b');", "<?php strpos('abc', 'b') !== false;");
    }

    #[test]
    fn folds_a_negation_into_an_identical_check() {
        check(
            "<?php return ! str_contains('abc', 'b');",
            "<?php return strpos('abc', 'b') === false;",
        );
    }

    #[test]
    fn keeps_variable_arguments() {
        check(
            "<?php str_contains($haystack, 'ab'); str_contains('abc', $needle);",
            "<?php strpos($haystack, 'ab') !== false; strpos('abc', $needle) !== false;",
        );
    }

    #[test]
    fn parenthesizes_the_check_under_a_tighter_operator() {
        check(
            "<?php $label = 'found: ' . str_contains($haystack, $needle);",
            "<?php $label = 'found: ' . (strpos($haystack, $needle) !== false);",
        );
    }

    #[test]
    fn skips_a_call_with_named_arguments() {
        check(
            "<?php str_contains(needle: 'a', haystack: $text);",
            "<?php str_contains(needle: 'a', haystack: $text);",
        );
    }

    #[test]
    fn skips_another_function() {
        check("<?php strpos('abc', 'b');", "<?php strpos('abc', 'b');");
    }
}
