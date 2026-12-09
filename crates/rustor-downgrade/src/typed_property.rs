//! Downgrades a PHP 7.4 typed property to an untyped one documented by a `@var` tag: `private ?string $name = null;`
//! becomes `/** @var string|null */ private $name;`, as an untyped property already defaults to null. An existing
//! `@var` tag is kept as it is.
//!
//! A readonly or hooked property cannot drop its type, and an attributed one or one behind a plain comment has no
//! docblock to write into, so those are left alone.

use php_parser::ast::{Node, StmtPropertyList};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::{
    add_tags, count_tags, doc_comment, property_leading_token, property_leading_token_mut,
};
use rustor_base::rule::internal::downgrade::{each_class_property, mixed_array_doc_type};
use rustor_base::rule::internal::funccall::is_constant;
use rustor_base::rule::internal::nodeutil::text;

/// Moves property types into `@var` tags.
pub struct TypedProperty;

impl Rule for TypedProperty {
    fn name(&self) -> &'static str {
        "downgrade-typed-property"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        each_class_property(root, &mut |property, self_class| {
            let Some(type_node) = &property.r#type else {
                return;
            };
            if property.hooks.is_some() || is_readonly(property) {
                return;
            }
            let Some(carrier) = property_leading_token(property) else {
                return;
            };
            let has_var = doc_comment(Some(carrier)).is_some_and(|(_, comment)| count_tags(comment, "@var") > 0);
            if !has_var {
                let Some(type_doc) = mixed_array_doc_type(type_node, self_class) else {
                    return;
                };
                let Some(carrier) = property_leading_token_mut(property) else {
                    return;
                };
                if !add_tags(arena, Some(carrier), &[format!("@var {type_doc}")]) {
                    return;
                }
            }
            changed = true;
            if matches!(property.r#type, Some(Node::Nullable(_)))
                && let Some(Node::StmtProperty(first)) =
                    property.props.as_deref_mut().and_then(|props| props.first_mut())
                && first.expr.as_ref().is_some_and(|expr| is_constant(expr, "null"))
            {
                first.equal_tkn = None;
                first.expr = None;
            }
            property.r#type = None;
        });
        changed
    }
}

fn is_readonly(property: &StmtPropertyList<'_>) -> bool {
    property
        .modifiers
        .iter()
        .flatten()
        .any(|modifier| matches!(modifier, Node::Identifier(identifier) if text(identifier.value).eq_ignore_ascii_case("readonly")))
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::TypedProperty;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&TypedProperty, Version::new(8, 4), source, expected);
    }

    #[test]
    fn documents_a_scalar_type() {
        check(
            "<?php\nclass Fixture\n{\n    private string $property;\n}",
            "<?php\nclass Fixture\n{\n    /**\n     * @var string\n     */\n    private $property;\n}",
        );
    }

    #[test]
    fn drops_a_null_default_of_a_nullable_type() {
        check(
            "<?php\nclass Fixture\n{\n    private ?string $property = null;\n}",
            "<?php\nclass Fixture\n{\n    /**\n     * @var string|null\n     */\n    private $property;\n}",
        );
    }

    #[test]
    fn keeps_another_default() {
        check(
            "<?php\nclass Fixture\n{\n    protected ?string $test = \"test\";\n}",
            "<?php\nclass Fixture\n{\n    /**\n     * @var string|null\n     */\n    protected $test = \"test\";\n}",
        );
    }

    #[test]
    fn fully_qualifies_a_class_and_sorts_a_union() {
        check(
            "<?php\nnamespace App;\nclass Foo\n{\n    private Foo|Bar|false $prop;\n}",
            "<?php\nnamespace App;\nclass Foo\n{\n    /**\n     * @var \\App\\Bar|\\App\\Foo|false\n     */\n    private $prop;\n}",
        );
    }

    #[test]
    fn appends_to_an_existing_docblock() {
        check(
            "<?php\nclass Fixture\n{\n    /**\n     * The best one\n     */\n    private ?string $property;\n}",
            "<?php\nclass Fixture\n{\n    /**\n     * The best one\n     * @var string|null\n     */\n    private $property;\n}",
        );
    }

    #[test]
    fn keeps_an_existing_var_tag() {
        check(
            "<?php\nclass Fixture\n{\n    /**\n     * @var string[]\n     */\n    private array $items;\n}",
            "<?php\nclass Fixture\n{\n    /**\n     * @var string[]\n     */\n    private $items;\n}",
        );
    }

    #[test]
    fn leaves_a_readonly_property_untouched() {
        check(
            "<?php\nclass Fixture\n{\n    private readonly string $property;\n}",
            "<?php\nclass Fixture\n{\n    private readonly string $property;\n}",
        );
    }
}
