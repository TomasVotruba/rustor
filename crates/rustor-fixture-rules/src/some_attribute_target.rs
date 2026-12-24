//! Renames every attribute to `\SomeNewAttribute`, as the SomeAttributeTargetRector of Rector's nowdoc printing test
//! does: the arguments of the attribute print as they were written.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::fully_qualified_name;
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token};

/// Renames every attribute to `\SomeNewAttribute`.
pub struct SomeAttributeTarget;

impl Rule for SomeAttributeTarget {
    fn name(&self) -> &'static str {
        "some-attribute-target"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["#["]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::Attribute(attribute) = node {
                let trivia = attribute
                    .name
                    .as_ref()
                    .and_then(leading_token)
                    .and_then(|token| token.free_floating);
                attribute.name = Some(fully_qualified_name(context.arena, "SomeNewAttribute", trivia));
                changed = true;
            }
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::SomeAttributeTarget;
    use rustor_base::testing::assert_rule;

    #[test]
    fn keeps_a_nowdoc_argument_as_written() {
        assert_rule(
            &SomeAttributeTarget,
            "<?php\nfinal readonly class Fixture\n{\n    public function __construct(\n        #[\\SomeAttribute(\n            <<<'SOME_VALUE_TEXT'\n                execute ($id: ID!) {\n                    run(id: $id) {\n                        data {\n                            id\n                        }\n                    }\n                }\n                SOME_VALUE_TEXT,\n        )]\n        private object $query,\n    ) {}\n}\n",
            "<?php\nfinal readonly class Fixture\n{\n    public function __construct(\n        #[\\SomeNewAttribute(\n            <<<'SOME_VALUE_TEXT'\n                execute ($id: ID!) {\n                    run(id: $id) {\n                        data {\n                            id\n                        }\n                    }\n                }\n                SOME_VALUE_TEXT,\n        )]\n        private object $query,\n    ) {}\n}\n",
        );
    }

    #[test]
    fn renames_the_attribute_of_a_class_and_a_method() {
        assert_rule(
            &SomeAttributeTarget,
            "<?php\n#[First]\nclass Name\n{\n    #[Second('value')]\n    public function run()\n    {\n    }\n}\n",
            "<?php\n#[\\SomeNewAttribute]\nclass Name\n{\n    #[\\SomeNewAttribute('value')]\n    public function run()\n    {\n    }\n}\n",
        );
    }
}
