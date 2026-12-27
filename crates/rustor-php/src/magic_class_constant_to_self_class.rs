//! Rewrites the `__CLASS__` magic constant into `self::class`. Both name the
//! class whose body the code sits in, the using class inside a trait. Rector
//! also rewrites it in a closure or arrow function, whose scope may be rebound,
//! but code outside any class body is left alone, where `self` does not compile.

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classscope::{self, Kind};
use rustor_base::rule::internal::nodeutil::text;

/// Replaces `__CLASS__` with `self::class`.
#[derive(Default)]
pub struct MagicClassConstantToSelfClass {
    pub php_version: Option<Version>,
}

impl MagicClassConstantToSelfClass {
    pub fn new(php_version: Option<Version>) -> Self {
        MagicClassConstantToSelfClass { php_version }
    }
}

impl Rule for MagicClassConstantToSelfClass {
    fn name(&self) -> &'static str {
        "magic-class-constant-to-self-class"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(5, 5)))
        {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        classscope::walk_mut(root, &|_| (), &mut |node, scope| {
            let Node::ScalarMagicConstant(constant) = node else {
                return true;
            };
            if scope.kind != Kind::None && text(constant.value).eq_ignore_ascii_case("__CLASS__") {
                *node = classscope::class_const_fetch(arena, "self", node);
                changed = true;
            }
            false
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&MagicClassConstantToSelfClass::default(), source, expected);
    }

    #[test]
    fn rewrites_class_in_a_method() {
        check(
            "<?php class Foo { public function run() { return __CLASS__; } }",
            "<?php class Foo { public function run() { return self::class; } }",
        );
    }

    #[test]
    fn rewrites_class_in_a_trait() {
        check(
            "<?php trait Foo { public function run() { return __CLASS__; } }",
            "<?php trait Foo { public function run() { return self::class; } }",
        );
    }

    #[test]
    fn rewrites_a_class_constant_value() {
        check(
            "<?php class Foo { const NAME = __CLASS__; }",
            "<?php class Foo { const NAME = self::class; }",
        );
    }

    #[test]
    fn keeps_class_outside_a_class() {
        let source = "<?php function run() { return __CLASS__; }";
        check(source, source);
    }

    #[test]
    fn keeps_class_in_a_function_declared_in_a_method() {
        let source = "<?php class Foo { public function run() { function inner() { return __CLASS__; } } }";
        check(source, source);
    }

    #[test]
    fn rewrites_class_in_a_closure() {
        check(
            "<?php class Foo { public function run() { return function () { return __CLASS__; }; } }",
            "<?php class Foo { public function run() { return function () { return self::class; }; } }",
        );
    }

    #[test]
    fn rewrites_class_in_an_arrow_function() {
        check(
            "<?php class Foo { public function run() { return fn () => __CLASS__; } }",
            "<?php class Foo { public function run() { return fn () => self::class; } }",
        );
    }

    #[test]
    fn keeps_other_magic_constants() {
        let source = "<?php class Foo { public function run() { return __FUNCTION__; } }";
        check(source, source);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php class Foo { public function run() { return __CLASS__; } }";
        assert_rule(
            &MagicClassConstantToSelfClass::new(Some(Version::new(5, 4))),
            source,
            source,
        );
    }
}
