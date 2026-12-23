//! Prepends the explicit `public` PSR-12 requires to a class constant declared without a visibility.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::visibility;

/// Declares the explicit visibility on every visibility-less class constant.
#[derive(Default)]
pub struct AddConstantVisibility;

impl AddConstantVisibility {
    pub fn new() -> Self {
        AddConstantVisibility
    }
}

impl Rule for AddConstantVisibility {
    fn name(&self) -> &'static str {
        "add-constant-visibility"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClassConstList(list) = node
                && !visibility::has(list.modifiers.as_deref())
            {
                visibility::insert(context.arena, &mut list.modifiers, Some(&mut list.const_tkn));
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
        assert_rule(&AddConstantVisibility::new(), source, expected);
    }

    #[test]
    fn adds_public_to_a_bare_class_constant() {
        check(
            "<?php class A { const NAME = 1; }",
            "<?php class A { public const NAME = 1; }",
        );
    }

    #[test]
    fn keeps_public_before_final() {
        check(
            "<?php class A { final const NAME = 1; }",
            "<?php class A { final public const NAME = 1; }",
        );
    }

    #[test]
    fn preserves_indentation_of_a_bare_constant() {
        check(
            "<?php\nclass A\n{\n    const NAME = 1;\n}",
            "<?php\nclass A\n{\n    public const NAME = 1;\n}",
        );
    }

    #[test]
    fn leaves_an_already_public_constant_untouched() {
        check(
            "<?php class A { public const NAME = 1; }",
            "<?php class A { public const NAME = 1; }",
        );
    }

    #[test]
    fn leaves_a_protected_constant_untouched() {
        check(
            "<?php class A { protected const NAME = 1; }",
            "<?php class A { protected const NAME = 1; }",
        );
    }

    #[test]
    fn leaves_a_private_constant_untouched() {
        check(
            "<?php class A { private const NAME = 1; }",
            "<?php class A { private const NAME = 1; }",
        );
    }

    #[test]
    fn leaves_a_free_standing_constant_untouched() {
        check("<?php const NAME = 1;", "<?php const NAME = 1;");
    }
}
