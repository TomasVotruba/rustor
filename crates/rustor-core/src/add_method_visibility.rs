//! Prepends the explicit `public` PSR-12 requires to a class method declared without a visibility.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::visibility;

/// Declares the explicit visibility on every visibility-less class method.
#[derive(Default)]
pub struct AddMethodVisibility;

impl AddMethodVisibility {
    pub fn new() -> Self {
        AddMethodVisibility
    }
}

impl Rule for AddMethodVisibility {
    fn name(&self) -> &'static str {
        "add-method-visibility"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClassMethod(method) = node
                && !visibility::has(method.modifiers.as_deref())
            {
                visibility::insert(context.arena, &mut method.modifiers, Some(&mut method.function_tkn));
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
        assert_rule(&AddMethodVisibility::new(), source, expected);
    }

    #[test]
    fn adds_public_to_a_bare_method() {
        check(
            "<?php class A { function run() {} }",
            "<?php class A { public function run() {} }",
        );
    }

    #[test]
    fn keeps_public_before_static() {
        check(
            "<?php class A { static function make() {} }",
            "<?php class A { public static function make() {} }",
        );
    }

    #[test]
    fn puts_public_after_abstract() {
        check(
            "<?php abstract class A { abstract function make(); }",
            "<?php abstract class A { abstract public function make(); }",
        );
    }

    #[test]
    fn puts_public_after_final() {
        check(
            "<?php class A { final function make() {} }",
            "<?php class A { final public function make() {} }",
        );
    }

    #[test]
    fn preserves_indentation_of_a_bare_method() {
        check(
            "<?php\nclass A\n{\n    function run()\n    {\n    }\n}",
            "<?php\nclass A\n{\n    public function run()\n    {\n    }\n}",
        );
    }

    #[test]
    fn leaves_an_already_public_method_untouched() {
        check(
            "<?php class A { public function run() {} }",
            "<?php class A { public function run() {} }",
        );
    }

    #[test]
    fn leaves_a_protected_method_untouched() {
        check(
            "<?php class A { protected function run() {} }",
            "<?php class A { protected function run() {} }",
        );
    }

    #[test]
    fn leaves_a_private_method_untouched() {
        check(
            "<?php class A { private function run() {} }",
            "<?php class A { private function run() {} }",
        );
    }

    #[test]
    fn leaves_a_free_function_untouched() {
        check("<?php function run() {}", "<?php function run() {}");
    }
}
