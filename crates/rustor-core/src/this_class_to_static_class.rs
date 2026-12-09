//! Rewrites `$this::class` into `static::class`, or `self::class` inside a
//! final class, where nothing can extend the class and both resolve to the
//! same name. It requires PHP 8.0+.

use php_parser::ast::{ExprClassConstFetch, Node};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classscope::{self, Kind};
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::leading_token;

/// Replaces `$this::class` with `static::class` or `self::class`.
#[derive(Default)]
pub struct ThisClassToStaticClass {
    pub php_version: Option<Version>,
}

impl ThisClassToStaticClass {
    pub fn new(php_version: Option<Version>) -> Self {
        ThisClassToStaticClass { php_version }
    }
}

impl Rule for ThisClassToStaticClass {
    fn name(&self) -> &'static str {
        "this-class-to-static-class"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 0)))
        {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        // a class body names its fetches; traits, enums, interfaces and
        // functions name none
        classscope::walk_mut(root, &classscope::has_final_modifier, &mut |node, scope| {
            if scope.kind != Kind::Class {
                return true;
            }
            let Node::ExprClassConstFetch(fetch) = node else {
                return true;
            };
            if !is_this_class(fetch) {
                return true;
            }
            let keyword = if scope.class == Some(true) { "self" } else { "static" };
            let trivia = fetch
                .class
                .as_ref()
                .and_then(leading_token)
                .and_then(|leading| leading.free_floating);
            fetch.class = Some(classscope::keyword(arena, keyword, trivia));
            changed = true;
            true
        });
        changed
    }
}

/// Whether a fetch is `$this::class`.
fn is_this_class(fetch: &ExprClassConstFetch<'_>) -> bool {
    let Some(Node::ExprVariable(variable)) = &fetch.class else {
        return false;
    };
    if identifier_name(variable.name.as_ref()) != Some("$this") {
        return false;
    }
    matches!(&fetch.r#const, Some(Node::Identifier(constant)) if text(constant.value).eq_ignore_ascii_case("class"))
}

#[cfg(test)]
mod tests {
    use super::ThisClassToStaticClass;
    use php_parser::version::Version;
    use rustor_base::testing::{apply_and_print, assert_rule};

    fn check(source: &str, expected: &str) {
        assert_rule(&ThisClassToStaticClass::default(), source, expected);
    }

    #[test]
    fn rewrites_to_static_in_a_non_final_class() {
        check(
            "<?php\nclass Some\n{\n    public function run()\n    {\n        return $this::class;\n    }\n}",
            "<?php\nclass Some\n{\n    public function run()\n    {\n        return static::class;\n    }\n}",
        );
    }

    #[test]
    fn rewrites_to_self_in_a_final_class() {
        check(
            "<?php\nfinal class Some\n{\n    public function run()\n    {\n        return $this::class;\n    }\n}",
            "<?php\nfinal class Some\n{\n    public function run()\n    {\n        return self::class;\n    }\n}",
        );
    }

    #[test]
    fn rewrites_to_static_in_an_abstract_class() {
        check(
            "<?php abstract class Some { function run() { return $this::class; } }",
            "<?php abstract class Some { function run() { return static::class; } }",
        );
    }

    #[test]
    fn rewrites_inside_a_closure_of_the_class() {
        check(
            "<?php final class Some { function run() { return fn() => $this::class; } }",
            "<?php final class Some { function run() { return fn() => self::class; } }",
        );
    }

    #[test]
    fn rewrites_to_static_in_an_anonymous_class() {
        check(
            "<?php $object = new class { function run() { return $this::class; } };",
            "<?php $object = new class { function run() { return static::class; } };",
        );
    }

    #[test]
    fn uses_the_innermost_class() {
        check(
            "<?php final class Outer { function run() { $inner = new class { function run() { return $this::class; } }; return $this::class; } }",
            "<?php final class Outer { function run() { $inner = new class { function run() { return static::class; } }; return self::class; } }",
        );
    }

    #[test]
    fn names_an_anonymous_class_argument_by_the_outer_class() {
        check(
            "<?php final class Outer { function run() { return new class($this::class) {}; } }",
            "<?php final class Outer { function run() { return new class(self::class) {}; } }",
        );
    }

    #[test]
    fn keeps_the_leading_comment() {
        check(
            "<?php class Some { function run() { return /* name */ $this::class; } }",
            "<?php class Some { function run() { return /* name */ static::class; } }",
        );
    }

    #[test]
    fn leaves_a_trait_untouched() {
        let source = "<?php trait Some { function run() { return $this::class; } }";
        check(source, source);
    }

    #[test]
    fn leaves_an_enum_untouched() {
        let source = "<?php enum Some { case A; function run() { return $this::class; } }";
        check(source, source);
    }

    #[test]
    fn leaves_code_outside_a_class_untouched() {
        let source = "<?php $name = $this::class;";
        check(source, source);
    }

    #[test]
    fn leaves_a_function_declared_in_a_method_untouched() {
        let source = "<?php class Some { function run() { function inner() { return $this::class; } } }";
        check(source, source);
    }

    #[test]
    fn leaves_another_variable_untouched() {
        let source = "<?php final class Some { function run($object) { return $object::class; } }";
        check(source, source);
    }

    #[test]
    fn leaves_a_constant_fetch_untouched() {
        let source = "<?php final class Some { const A = 1; function run() { return $this::A; } }";
        check(source, source);
    }

    #[test]
    fn leaves_a_static_property_fetch_untouched() {
        let source = "<?php final class Some { public static $bar; function run() { return $this::$bar; } }";
        check(source, source);
    }

    #[test]
    fn leaves_self_class_untouched() {
        let source = "<?php final class Some { function run() { return self::class; } }";
        check(source, source);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php class Some { function run() { return $this::class; } }";
        let rule = ThisClassToStaticClass::new(Some(Version::new(7, 4)));
        assert_eq!(apply_and_print(&rule, source), source);
    }
}
