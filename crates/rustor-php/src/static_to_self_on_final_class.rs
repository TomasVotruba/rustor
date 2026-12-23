//! Rewrites `static::class` into `self::class` inside a final class, where
//! nothing can extend the class and both name it. A closure or arrow function
//! is left alone, since its bound `$this` can change what `static` resolves to.

use php_parser::ast::{ExprClassConstFetch, Node};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::{classscope, nodewalk};

/// Replaces `static::class` with `self::class` in a final class.
#[derive(Default)]
pub struct StaticToSelfOnFinalClass {
    php_version: Option<Version>,
}

impl StaticToSelfOnFinalClass {
    pub fn with_version(php_version: Option<Version>) -> Self {
        StaticToSelfOnFinalClass { php_version }
    }
}

impl Rule for StaticToSelfOnFinalClass {
    fn name(&self) -> &'static str {
        "static-to-self-on-final-class"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["static"]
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
        classscope::walk_mut(root, &classscope::has_final_modifier, &mut |node, scope| {
            let Node::ExprClassConstFetch(fetch) = node else {
                return true;
            };
            if !is_static_class(fetch) {
                return true;
            }
            if scope.kind != classscope::Kind::Class || scope.class != Some(true) || scope.in_closure {
                return true;
            }
            let trivia = fetch
                .class
                .as_ref()
                .and_then(nodewalk::leading_token)
                .and_then(|leading| leading.free_floating);
            fetch.class = Some(classscope::keyword(arena, "self", trivia));
            changed = true;
            true
        });
        changed
    }
}

/// Whether a fetch is `static::class`.
fn is_static_class(fetch: &ExprClassConstFetch<'_>) -> bool {
    matches!(&fetch.class, Some(Node::Identifier(keyword)) if text(keyword.value).eq_ignore_ascii_case("static"))
        && matches!(&fetch.r#const, Some(Node::Identifier(constant)) if text(constant.value).eq_ignore_ascii_case("class"))
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::StaticToSelfOnFinalClass;
    use rustor_base::testing::assert_rule;

    fn assert(source: &str, expected: &str) {
        assert_rule(&StaticToSelfOnFinalClass::default(), source, expected);
    }

    #[test]
    fn rewrites_static_class_in_a_final_class() {
        assert(
            r"<?php final class Foo { public function run() { return static::class; } }",
            r"<?php final class Foo { public function run() { return self::class; } }",
        );
    }

    #[test]
    fn keeps_static_class_in_a_class_that_can_be_extended() {
        assert(
            r"<?php abstract class Foo { public function run() { return static::class; } }",
            r"<?php abstract class Foo { public function run() { return static::class; } }",
        );
    }

    #[test]
    fn keeps_static_class_in_a_trait() {
        assert(
            r"<?php trait Foo { public function run() { return static::class; } }",
            r"<?php trait Foo { public function run() { return static::class; } }",
        );
    }

    #[test]
    fn keeps_other_static_constants() {
        assert(
            r"<?php final class Foo { const BAR = 1; public function run() { return static::BAR; } }",
            r"<?php final class Foo { const BAR = 1; public function run() { return static::BAR; } }",
        );
    }

    #[test]
    fn keeps_static_class_in_a_closure() {
        assert(
            r"<?php final class Foo { public function run() { return function () { return static::class; }; } }",
            r"<?php final class Foo { public function run() { return function () { return static::class; }; } }",
        );
    }

    #[test]
    fn keeps_static_class_in_a_nested_anonymous_class() {
        assert(
            r"<?php final class Foo { public function run() { return new class { public function run() { return static::class; } }; } }",
            r"<?php final class Foo { public function run() { return new class { public function run() { return static::class; } }; } }",
        );
    }

    #[test]
    fn skips_old_version() {
        let source = r"<?php final class Foo { public function run() { return static::class; } }";
        assert_rule(
            &StaticToSelfOnFinalClass::with_version(Some(Version::new(5, 4))),
            source,
            source,
        );
    }
}
