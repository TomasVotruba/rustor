//! Folds `is_array($x) || $x instanceof Traversable` into `is_iterable($x)`, the check PHP 7.1 added.

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::{arrayorinstance, nodewalk};

/// Replaces an array-or-Traversable check with is_iterable().
#[derive(Default)]
pub struct IsIterable {
    pub php_version: Option<Version>,
}

impl IsIterable {
    pub fn new(php_version: Option<Version>) -> Self {
        IsIterable { php_version }
    }
}

impl Rule for IsIterable {
    fn name(&self) -> &'static str {
        "is-iterable"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["traversable"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 1)))
        {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        nodewalk::replace(root, &mut |node| {
            let folded = arrayorinstance::fold(arena, node, "Traversable", "is_iterable");
            changed |= folded.is_some();
            folded
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::IsIterable;
    use php_parser::version::Version;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&IsIterable::default(), source, expected);
    }

    #[test]
    fn folds_an_imported_traversable_check() {
        check(
            "<?php namespace App; use Traversable; $ok = is_array($foo) || $foo instanceof Traversable;",
            "<?php namespace App; use Traversable; $ok = is_iterable($foo);",
        );
    }

    #[test]
    fn folds_a_root_qualified_check_written_instanceof_first() {
        check(
            r"<?php namespace App; return $foo->items instanceof \Traversable || is_array($foo->items);",
            "<?php namespace App; return is_iterable($foo->items);",
        );
    }

    #[test]
    fn drops_the_leading_backslash_of_the_call() {
        check(
            r"<?php namespace App; if (\is_array($foo) || $foo instanceof \Traversable) {}",
            "<?php namespace App; if (is_iterable($foo)) {}",
        );
    }

    #[test]
    fn folds_a_global_namespace_check() {
        check(
            "<?php if (is_array($foo) || $foo instanceof Traversable) {}",
            "<?php if (is_iterable($foo)) {}",
        );
    }

    #[test]
    fn leaves_a_namespaced_traversable_untouched() {
        let source = "<?php namespace App; $ok = is_array($foo) || $foo instanceof Traversable;";
        check(source, source);
    }

    #[test]
    fn leaves_differing_expressions_untouched() {
        let source = r"<?php $ok = is_array($foo2) || $foo instanceof \Traversable;";
        check(source, source);
    }

    #[test]
    fn leaves_another_type_check_untouched() {
        let source = r"<?php $ok = is_string($foo) || $foo instanceof \Traversable;";
        check(source, source);
    }

    #[test]
    fn leaves_a_method_call_untouched_it_would_run_once_less() {
        let source = r"<?php $ok = is_array($foo->get()) || $foo->get() instanceof \Traversable;";
        check(source, source);
    }

    #[test]
    fn skips_old_version() {
        let source = r"<?php $ok = is_array($foo) || $foo instanceof \Traversable;";
        assert_rule(&IsIterable::new(Some(Version::new(7, 0))), source, source);
    }
}
