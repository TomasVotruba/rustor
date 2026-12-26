//! Folds `is_array($x) || $x instanceof Countable` into `is_countable($x)`, the check PHP 7.3 added.

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::{arrayorinstance, nodewalk};

/// Replaces an array-or-Countable check with is_countable().
#[derive(Default)]
pub struct IsCountable {
    pub php_version: Option<Version>,
}

impl IsCountable {
    pub fn new(php_version: Option<Version>) -> Self {
        IsCountable { php_version }
    }
}

impl Rule for IsCountable {
    fn name(&self) -> &'static str {
        "is-countable"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["countable"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 3)))
        {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        nodewalk::replace(root, &mut |node| {
            let folded = arrayorinstance::fold(arena, node, "Countable", "is_countable");
            changed |= folded.is_some();
            folded
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::IsCountable;
    use php_parser::version::Version;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&IsCountable::default(), source, expected);
    }

    #[test]
    fn folds_an_imported_countable_check() {
        check(
            "<?php namespace App; use Countable; $ok = is_array($foo) || $foo instanceof Countable;",
            "<?php namespace App; use Countable; $ok = is_countable($foo);",
        );
    }

    #[test]
    fn folds_a_root_qualified_check_written_instanceof_first() {
        check(
            r"<?php namespace App; return $foo->items instanceof \Countable || is_array($foo->items);",
            "<?php namespace App; return is_countable($foo->items);",
        );
    }

    #[test]
    fn drops_the_leading_backslash_of_the_call() {
        check(
            r"<?php namespace App; if (\is_array($foo) || $foo instanceof \Countable) {}",
            "<?php namespace App; if (is_countable($foo)) {}",
        );
    }

    #[test]
    fn folds_a_global_namespace_check() {
        check(
            "<?php if (is_array($foo) || $foo instanceof Countable) {}",
            "<?php if (is_countable($foo)) {}",
        );
    }

    #[test]
    fn leaves_a_namespaced_countable_untouched() {
        let source = "<?php namespace App; $ok = is_array($foo) || $foo instanceof Countable;";
        check(source, source);
    }

    #[test]
    fn leaves_differing_expressions_untouched() {
        let source = r"<?php $ok = is_array($foo2) || $foo instanceof \Countable;";
        check(source, source);
    }

    #[test]
    fn leaves_another_type_check_untouched() {
        let source = r"<?php $ok = is_string($foo) || $foo instanceof \Countable;";
        check(source, source);
    }

    #[test]
    fn leaves_a_method_call_untouched_it_would_run_once_less() {
        let source = r"<?php $ok = is_array($foo->get()) || $foo->get() instanceof \Countable;";
        check(source, source);
    }

    #[test]
    fn skips_old_version() {
        let source = r"<?php $ok = is_array($foo) || $foo instanceof \Countable;";
        assert_rule(&IsCountable::new(Some(Version::new(7, 2))), source, source);
    }
}
