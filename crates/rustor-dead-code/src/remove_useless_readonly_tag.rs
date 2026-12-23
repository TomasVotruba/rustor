//! Drops a bare `@readonly` tag from a class, property or promoted parameter
//! that already carries the native `readonly` modifier.

use php_parser::ast::Node;
use php_parser::visitor::leading::leading_token_mut;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::propertyinit::has_modifier;

/// Removes `@readonly` tags the `readonly` modifier makes redundant.
pub struct RemoveUselessReadonlyTag;

impl Rule for RemoveUselessReadonlyTag {
    fn name(&self) -> &'static str {
        "remove-useless-readonly-tag"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["@readonly"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let readonly = match node {
                Node::StmtClass(class) => has_modifier(class.modifiers.as_deref(), "readonly"),
                Node::StmtPropertyList(property) => has_modifier(property.modifiers.as_deref(), "readonly"),
                Node::Parameter(parameter) => has_modifier(parameter.modifiers.as_deref(), "readonly"),
                _ => false,
            };
            if readonly
                && docblock::remove_tags(context.arena, leading_token_mut(node), |tag| {
                    tag.name == "@readonly" && tag.description.is_empty()
                })
            {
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

    #[test]
    fn removes_the_tag_from_a_readonly_class() {
        assert_rule(
            &RemoveUselessReadonlyTag,
            "<?php\n/**\n * @readonly\n */\nfinal readonly class SomeClass\n{\n}",
            "<?php\nfinal readonly class SomeClass\n{\n}",
        );
    }

    #[test]
    fn removes_the_tag_from_a_readonly_property_and_promoted_parameter() {
        assert_rule(
            &RemoveUselessReadonlyTag,
            "<?php
final class SomeClass
{
    /**
     * @readonly
     */
    private readonly string $name;

    public function __construct(
        /**
         * @readonly
         */
        private readonly string $other
    ) {
    }
}",
            "<?php
final class SomeClass
{
    private readonly string $name;

    public function __construct(
        private readonly string $other
    ) {
    }
}",
        );
    }

    #[test]
    fn keeps_a_described_tag_and_a_tag_over_a_writable_property() {
        let source = "<?php
final class SomeClass
{
    /**
     * @readonly some desc
     */
    private readonly string $name;

    /**
     * @readonly
     */
    private string $other;
}";
        assert_rule(&RemoveUselessReadonlyTag, source, source);
    }
}
