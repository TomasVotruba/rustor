//! Replaces a null limit passed to `preg_split()` with 0, which PHP has always read null as, since PHP 8.1
//! deprecates null for the int parameter. A value known to be null, such as a
//! variable assigned one, stays with a `?? 0` instead, as it may change where the types do not see it.

use std::collections::HashSet;

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::node_id;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::nullargument::{self, Nulls};

/// Rewrites `preg_split($pattern, $subject, null)` to `preg_split($pattern, $subject, 0)`.
#[derive(Default)]
pub struct NullToStrictIntPregSplitLimitArg {
    php_version: Option<Version>,
}

impl NullToStrictIntPregSplitLimitArg {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_version(php_version: Version) -> Self {
        NullToStrictIntPregSplitLimitArg {
            php_version: Some(php_version),
        }
    }
}

impl Rule for NullToStrictIntPregSplitLimitArg {
    fn name(&self) -> &'static str {
        "null-to-strict-int-preg-split-limit-arg"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["preg_split"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 1)))
        {
            return false;
        }

        let limits: HashSet<usize> = {
            let tree = &*root;
            let nulls = Nulls::new(tree, context.file_object_types(tree));
            let mut limits = HashSet::new();
            inspect(tree, &mut |node| {
                if let Some(call) = nullargument::called(node, "preg_split")
                    && let Some(argument) = nullargument::find(call, "limit", Some(2))
                    && argument.expr.as_ref().is_some_and(|expr| nulls.holds(expr))
                {
                    limits.insert(node_id(node));
                }
                true
            });
            limits
        };

        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if !limits.contains(&node_id(node)) {
                return true;
            }
            let Node::ExprFunctionCall(call) = node else {
                return true;
            };
            let Some(argument) = nullargument::find_mut(call, "limit", Some(2)) else {
                return true;
            };
            nullargument::replace(arena, argument, nullargument::zero(arena));
            changed = true;
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&NullToStrictIntPregSplitLimitArg::new(), source, expected);
    }

    #[test]
    fn replaces_a_null_limit() {
        check(
            r"<?php preg_split('/\s/', $output, NULL, PREG_SPLIT_NO_EMPTY);",
            r"<?php preg_split('/\s/', $output, 0, PREG_SPLIT_NO_EMPTY);",
        );
    }

    #[test]
    fn replaces_a_null_limit_before_a_named_flag() {
        check(
            r"<?php preg_split('/\s/', $output, null, flags: PREG_SPLIT_NO_EMPTY);",
            r"<?php preg_split('/\s/', $output, 0, flags: PREG_SPLIT_NO_EMPTY);",
        );
    }

    #[test]
    fn replaces_a_named_null_limit() {
        check(
            r"<?php preg_split('/\s/', $output, flags: 0, limit: null);",
            r"<?php preg_split('/\s/', $output, flags: 0, limit: 0);",
        );
    }

    #[test]
    fn replaces_a_variable_holding_null() {
        check(
            r"<?php function run($output) { $limit = null; return preg_split('/\s/', $output, $limit); }",
            r"<?php function run($output) { $limit = null; return preg_split('/\s/', $output, $limit ?? 0); }",
        );
    }

    #[test]
    fn coalesces_a_null_a_closure_takes_by_reference() {
        check(
            "<?php function run($text) { $max = null; $split = function () use ($text, &$max) { return preg_split('/,/', $text, $max); }; $max = 2; return $split(); }",
            "<?php function run($text) { $max = null; $split = function () use ($text, &$max) { return preg_split('/,/', $text, $max ?? 0); }; $max = 2; return $split(); }",
        );
    }

    #[test]
    fn keeps_a_call_without_a_limit() {
        check(
            r"<?php preg_split('/\s/', $output);",
            r"<?php preg_split('/\s/', $output);",
        );
    }

    #[test]
    fn keeps_an_unknown_limit() {
        check(
            r"<?php preg_split('/\s/', $output, $limit);",
            r"<?php preg_split('/\s/', $output, $limit);",
        );
    }

    #[test]
    fn keeps_another_function() {
        check(
            r"<?php preg_match('/\s/', $output, null);",
            r"<?php preg_match('/\s/', $output, null);",
        );
    }

    #[test]
    fn skips_old_version() {
        let source = r"<?php preg_split('/\s/', $output, null);";
        assert_rule(
            &NullToStrictIntPregSplitLimitArg::with_version(Version::new(8, 0)),
            source,
            source,
        );
    }
}
