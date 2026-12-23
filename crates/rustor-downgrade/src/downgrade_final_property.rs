//! Turns the PHP 8.4 `final` property modifier into a `@final` docblock tag.

use php_parser::ast::Node;
use php_parser::visitor::leading::leading_token_mut;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::{add_final_tag, remove_final_modifier};
use rustor_base::rule::internal::nodewalk::{indentation, inspect_mut};

/// Replaces `final protected $foo;` with `/** @final */ protected $foo;`.
#[derive(Default)]
pub struct DowngradeFinalProperty;

impl Rule for DowngradeFinalProperty {
    fn name(&self) -> &'static str {
        "downgrade-final-property"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["final"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtPropertyList(property) = node else {
                return true;
            };
            let Some(modifiers) = property.modifiers.as_mut() else {
                return true;
            };
            if !remove_final_modifier(arena, modifiers) {
                return true;
            }
            changed = true;
            let indent = indentation(node);
            add_final_tag(arena, leading_token_mut(node), &indent);
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeFinalProperty;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradeFinalProperty, Version::new(8, 5), source, expected);
    }

    #[test]
    fn moves_the_modifier_to_a_new_docblock() {
        check(
            "<?php\nclass Fixture\n{\n    protected final $foo = 'bar';\n}",
            "<?php\nclass Fixture\n{\n    /**\n     * @final\n     */\n    protected $foo = 'bar';\n}",
        );
    }

    #[test]
    fn adds_the_tag_to_an_existing_docblock() {
        check(
            "<?php\nclass Fixture\n{\n    /**\n     * @var string\n     */\n    final protected $foo = 'bar';\n}",
            "<?php\nclass Fixture\n{\n    /**\n     * @var string\n     * @final\n     */\n    protected $foo = 'bar';\n}",
        );
    }

    #[test]
    fn keeps_an_existing_tag() {
        check(
            "<?php\ntrait Fixture\n{\n    /**\n     * @final\n     */\n    final protected string $foo = 'bar';\n}",
            "<?php\ntrait Fixture\n{\n    /**\n     * @final\n     */\n    protected string $foo = 'bar';\n}",
        );
    }

    #[test]
    fn skips_a_property_that_is_not_final() {
        check(
            "<?php\nclass Fixture\n{\n    public $foo;\n}",
            "<?php\nclass Fixture\n{\n    public $foo;\n}",
        );
    }
}
