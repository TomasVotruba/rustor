//! Adds `@var \DateTime` to every property without a `@var`, as the AddFullyQualifiedIdentifierDocblockRector of
//! Rector's docblock import test does: importing names then shortens it.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::{add_tags, count_tags, doc_comment, property_leading_token_mut};
use rustor_base::rule::internal::nodewalk::inspect_mut;

/// Adds `@var \DateTime` to every property without a `@var`.
pub struct AddFullyQualifiedIdentifierDocblock;

impl Rule for AddFullyQualifiedIdentifierDocblock {
    fn name(&self) -> &'static str {
        "add-fully-qualified-identifier-docblock"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtPropertyList(property) = node {
                let carrier = property_leading_token_mut(property);
                let has_var = doc_comment(carrier.as_deref().map(|token| &**token))
                    .is_some_and(|(_, comment)| count_tags(comment, "@var") > 0);
                if !has_var {
                    changed |= add_tags(context.arena, carrier, &["@var \\DateTime"]);
                }
            }
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::AddFullyQualifiedIdentifierDocblock;
    use rustor_base::testing::assert_rule;

    #[test]
    fn adds_the_var_tag() {
        assert_rule(
            &AddFullyQualifiedIdentifierDocblock,
            "<?php\nfinal class AddPropertyVar\n{\n    public $property;\n}\n",
            "<?php\nfinal class AddPropertyVar\n{\n    /**\n     * @var \\DateTime\n     */\n    public $property;\n}\n",
        );
    }

    #[test]
    fn skips_a_property_with_a_var_tag() {
        let source =
            "<?php\nfinal class AddPropertyVar\n{\n    /**\n     * @var int\n     */\n    public $property;\n}\n";
        assert_rule(&AddFullyQualifiedIdentifierDocblock, source, source);
    }
}
