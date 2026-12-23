//! Turns the PHP 8.5 `final` modifier of a promoted constructor parameter into a `@final` docblock tag.

use php_parser::ast::Node;
use php_parser::visitor::leading::leading_token_mut;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::{add_final_tag, remove_final_modifier};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{indentation, inspect_mut};

/// Replaces `__construct(final public string $id)` with a `@final`-tagged `public string $id`; a lone `final`
/// becomes `public`, which it implied.
#[derive(Default)]
pub struct DowngradeFinalPropertyPromotion;

impl Rule for DowngradeFinalPropertyPromotion {
    fn name(&self) -> &'static str {
        "downgrade-final-property-promotion"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["final"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if !matches!(node, Node::StmtClassMethod(_)) {
                return true;
            }
            let indent = indentation(node);
            let Node::StmtClassMethod(method) = node else {
                return true;
            };
            if !identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("__construct")) {
                return true;
            }
            for parameter_node in method.params.iter_mut().flat_map(|params| params.iter_mut()) {
                let Node::Parameter(parameter) = parameter_node else {
                    continue;
                };
                let Some(modifiers) = parameter.modifiers.as_mut() else {
                    continue;
                };
                if !remove_final_modifier(arena, modifiers) {
                    continue;
                }
                changed = true;
                add_final_tag(arena, leading_token_mut(parameter_node), &indent);
            }
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeFinalPropertyPromotion;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradeFinalPropertyPromotion, Version::new(8, 5), source, expected);
    }

    #[test]
    fn moves_the_modifier_to_a_docblock() {
        check(
            "<?php\nclass Fixture\n{\n    public function __construct(\n        final public string $id\n    ) {}\n}",
            "<?php\nclass Fixture\n{\n    public function __construct(\n        /**\n         * @final\n         */\n        public string $id\n    ) {}\n}",
        );
    }

    #[test]
    fn turns_a_lone_final_into_public() {
        check(
            "<?php\nclass Fixture\n{\n    public function __construct(final string $foo)\n    {\n    }\n}",
            "<?php\nclass Fixture\n{\n    public function __construct(/**\n     * @final\n     */\n    public string $foo)\n    {\n    }\n}",
        );
    }

    #[test]
    fn skips_a_readonly_promotion() {
        check(
            "<?php\nclass Fixture\n{\n    public function __construct(readonly string $id)\n    {\n    }\n}",
            "<?php\nclass Fixture\n{\n    public function __construct(readonly string $id)\n    {\n    }\n}",
        );
    }
}
