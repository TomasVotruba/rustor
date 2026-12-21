//! Replaces `get_called_class()` with `static::class`. It requires PHP 5.5+.

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classscope::{self, Kind};
use rustor_base::rule::internal::funccall;

/// Replaces `get_called_class()` with `static::class`.
#[derive(Default)]
pub struct GetCalledClassToStaticClass {
    pub php_version: Option<Version>,
}

impl GetCalledClassToStaticClass {
    pub fn new(php_version: Option<Version>) -> Self {
        GetCalledClassToStaticClass { php_version }
    }
}

impl Rule for GetCalledClassToStaticClass {
    fn name(&self) -> &'static str {
        "get-called-class-to-static-class"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["get_called_class"]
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
        classscope::walk_mut(root, &classscope::is_final_or_anonymous, &mut |node, scope| {
            let Some(call) = funccall::named(node, "get_called_class", 0) else {
                return true;
            };
            if classscope::carries_comment(call.open_parenthesis_tkn)
                || classscope::carries_comment(call.close_parenthesis_tkn)
            {
                return true;
            }
            let is_final = scope.kind == Kind::Class && scope.class == Some(true);
            if scope.kind == Kind::Trait || (scope.kind == Kind::Class && !is_final) {
                *node = classscope::class_const_fetch(arena, "static", node);
                changed = true;
            }
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::GetCalledClassToStaticClass;
    use php_parser::version::Version;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&GetCalledClassToStaticClass::default(), source, expected);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php class Foo { public function run() { return get_called_class(); } }";
        assert_rule(
            &GetCalledClassToStaticClass::new(Some(Version::new(5, 4))),
            source,
            source,
        );
    }

    #[test]
    fn rewrites_the_call_in_a_class_that_can_be_extended() {
        check(
            r"<?php class Foo { public function run() { return get_called_class(); } }",
            r"<?php class Foo { public function run() { return static::class; } }",
        );
    }

    #[test]
    fn rewrites_the_call_in_a_trait() {
        check(
            r"<?php trait Foo { public function run() { return get_called_class(); } }",
            r"<?php trait Foo { public function run() { return static::class; } }",
        );
    }

    #[test]
    fn rewrites_the_call_in_a_closure() {
        check(
            r"<?php class Foo { public function run() { return fn () => get_called_class(); } }",
            r"<?php class Foo { public function run() { return fn () => static::class; } }",
        );
    }

    #[test]
    fn keeps_the_call_in_a_final_class() {
        let source = r"<?php final class Foo { public function run() { return get_called_class(); } }";
        check(source, source);
    }

    #[test]
    fn keeps_the_call_in_an_anonymous_class() {
        let source = r"<?php $foo = new class { public function run() { return get_called_class(); } };";
        check(source, source);
    }

    #[test]
    fn keeps_the_call_outside_a_class() {
        let source = r"<?php function run() { return get_called_class(); }";
        check(source, source);
    }

    #[test]
    fn keeps_the_call_in_an_enum() {
        let source = r"<?php enum Foo { public function run() { return get_called_class(); } }";
        check(source, source);
    }
}
