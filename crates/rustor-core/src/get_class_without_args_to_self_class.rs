//! Rewrites the argument-less `get_class()` and `get_parent_class()` calls PHP
//! 8.3 deprecated into `self::class` and `parent::class`, only where the
//! keyword resolves: `self` inside a class or trait, `parent` inside a class
//! that extends another.

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classscope::{self, Kind};
use rustor_base::rule::internal::funccall;

/// Replaces `get_class()` with `self::class` and `get_parent_class()` with
/// `parent::class`.
#[derive(Default)]
pub struct GetClassWithoutArgsToSelfClass {
    pub php_version: Option<Version>,
}

impl GetClassWithoutArgsToSelfClass {
    pub fn new(php_version: Option<Version>) -> Self {
        GetClassWithoutArgsToSelfClass { php_version }
    }
}

impl Rule for GetClassWithoutArgsToSelfClass {
    fn name(&self) -> &'static str {
        "get-class-without-args-to-self-class"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["get_class", "get_parent_class"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 3)))
        {
            return false;
        }
        let mut changed = false;
        let arena = context.arena;
        let has_parent = |class: &php_parser::ast::StmtClass<'_>| class.extends.is_some();
        classscope::walk_mut(root, &has_parent, &mut |node, scope| {
            let Node::ExprFunctionCall(call) = &*node else {
                return true;
            };
            if classscope::carries_comment(call.open_parenthesis_tkn)
                || classscope::carries_comment(call.close_parenthesis_tkn)
            {
                return true;
            }
            let has_self = matches!(scope.kind, Kind::Class | Kind::Trait);
            let has_parent = scope.kind == Kind::Class && scope.class == Some(true);
            let keyword = if has_self && funccall::named(node, "get_class", 0).is_some() {
                "self"
            } else if has_parent && funccall::named(node, "get_parent_class", 0).is_some() {
                "parent"
            } else {
                return true;
            };
            *node = classscope::class_const_fetch(arena, keyword, node);
            changed = true;
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::GetClassWithoutArgsToSelfClass;
    use php_parser::version::Version;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&GetClassWithoutArgsToSelfClass::default(), source, expected);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php class Some { function test() { return get_class(); } }";
        assert_rule(
            &GetClassWithoutArgsToSelfClass::new(Some(Version::new(8, 2))),
            source,
            source,
        );
    }

    #[test]
    fn rewrites_get_class_in_a_class() {
        check(
            "<?php\nclass Some\n{\n    public function test()\n    {\n        echo get_class();\n    }\n}",
            "<?php\nclass Some\n{\n    public function test()\n    {\n        echo self::class;\n    }\n}",
        );
    }

    #[test]
    fn rewrites_get_parent_class_in_a_class_with_a_parent() {
        check(
            r"<?php class Some extends Base { function test() { echo get_parent_class(); } }",
            r"<?php class Some extends Base { function test() { echo parent::class; } }",
        );
    }

    #[test]
    fn rewrites_both_in_a_concatenation() {
        check(
            r"<?php class Some extends Base { function test() { return get_class() . ' of ' . get_parent_class(); } }",
            r"<?php class Some extends Base { function test() { return self::class . ' of ' . parent::class; } }",
        );
    }

    #[test]
    fn rewrites_get_class_in_a_trait() {
        check(
            r"<?php trait Some { function test() { return get_class(); } }",
            r"<?php trait Some { function test() { return self::class; } }",
        );
    }

    #[test]
    fn rewrites_get_class_in_an_anonymous_class() {
        check(
            r"<?php $object = new class { function test() { return get_class(); } };",
            r"<?php $object = new class { function test() { return self::class; } };",
        );
    }

    #[test]
    fn rewrites_a_root_qualified_call_written_in_mixed_case() {
        check(
            r"<?php class Some { function test() { return \GET_CLASS(); } }",
            r"<?php class Some { function test() { return self::class; } }",
        );
    }

    #[test]
    fn keeps_a_leading_comment() {
        check(
            r"<?php class Some { function test() { return /* name */ get_class(); } }",
            r"<?php class Some { function test() { return /* name */ self::class; } }",
        );
    }

    #[test]
    fn leaves_get_parent_class_in_a_class_without_a_parent_untouched() {
        let source = r"<?php class Some { function test() { echo get_parent_class(); } }";
        check(source, source);
    }

    #[test]
    fn leaves_get_parent_class_in_a_trait_untouched() {
        let source = r"<?php trait Some { function test() { echo get_parent_class(); } }";
        check(source, source);
    }

    #[test]
    fn leaves_get_parent_class_of_an_anonymous_class_without_a_parent_untouched() {
        let source = r"<?php class Some extends Base { function test() { return new class { function test() { return get_parent_class(); } }; } }";
        check(source, source);
    }

    #[test]
    fn leaves_calls_outside_a_class_untouched() {
        let source = r"<?php echo get_class(); function test() { return get_class(); }";
        check(source, source);
    }

    #[test]
    fn leaves_calls_with_an_argument_untouched() {
        let source =
            r"<?php class Some { function test($object) { echo get_class($object), get_parent_class($object); } }";
        check(source, source);
    }

    #[test]
    fn leaves_a_namespaced_call_untouched() {
        let source = r"<?php class Some { function test() { return Other\get_class(); } }";
        check(source, source);
    }

    #[test]
    fn leaves_a_call_carrying_a_comment_untouched() {
        let source = r"<?php class Some { function test() { return get_class(/* me */); } }";
        check(source, source);
    }

    #[test]
    fn leaves_a_different_function_untouched() {
        let source = r"<?php class Some { function test() { return get_called_class(); } }";
        check(source, source);
    }
}
