//! Replaces `mktime()` called without arguments, deprecated in PHP 7.0, with
//! `time()`, which returns the same timestamp.

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nodewalk::inspect_mut;

/// Renames an argument-less `mktime()` to `time()`.
#[derive(Default)]
pub struct MktimeWithoutArgsToTime {
    pub php_version: Option<Version>,
}

impl MktimeWithoutArgsToTime {
    pub fn new(php_version: Option<Version>) -> Self {
        MktimeWithoutArgsToTime { php_version }
    }
}

impl Rule for MktimeWithoutArgsToTime {
    fn name(&self) -> &'static str {
        "mktime-without-args-to-time"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["mktime"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if funccall::named(node, "mktime", 0).is_some()
                && let Node::ExprFunctionCall(call) = node
            {
                funccall::rename(context.arena, call, "time");
                changed = true;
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

    fn check(source: &str, expected: &str) {
        assert_rule(&MktimeWithoutArgsToTime::default(), source, expected);
    }

    #[test]
    fn renames_an_argument_less_mktime() {
        check("<?php $now = mktime();", "<?php $now = time();");
    }

    #[test]
    fn renames_a_root_qualified_call() {
        check("<?php $now = \\mktime();", "<?php $now = \\time();");
    }

    #[test]
    fn leaves_mktime_with_arguments_untouched() {
        check("<?php $time = mktime(1, 2, 3);", "<?php $time = mktime(1, 2, 3);");
    }

    #[test]
    fn leaves_a_first_class_callable_untouched() {
        check("<?php $f = mktime(...);", "<?php $f = mktime(...);");
    }

    #[test]
    fn leaves_a_namespaced_function_untouched() {
        check("<?php $now = Clock\\mktime();", "<?php $now = Clock\\mktime();");
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php $now = mktime();";
        assert_rule(&MktimeWithoutArgsToTime::new(Some(Version::new(5, 6))), source, source);
    }
}
