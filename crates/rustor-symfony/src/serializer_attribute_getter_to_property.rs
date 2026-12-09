//! Reads the Serializer attributes' public properties instead of their getters, deprecated in Symfony 7.4.

use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::symfony::{PropertyByGetterByClass, getters_to_properties};

/// Each Serializer attribute's getters and their properties.
const PROPERTY_BY_GETTER_BY_CLASS: PropertyByGetterByClass<'static> = &[
    (
        "Symfony\\Component\\Serializer\\Attribute\\Context",
        &[
            ("getContext", "context"),
            ("getNormalizationContext", "normalizationContext"),
            ("getDenormalizationContext", "denormalizationContext"),
            ("getGroups", "groups"),
        ],
    ),
    (
        "Symfony\\Component\\Serializer\\Attribute\\DiscriminatorMap",
        &[
            ("getTypeProperty", "typeProperty"),
            ("getMapping", "mapping"),
            ("getDefaultType", "defaultType"),
        ],
    ),
    (
        "Symfony\\Component\\Serializer\\Attribute\\Groups",
        &[("getGroups", "groups")],
    ),
    (
        "Symfony\\Component\\Serializer\\Attribute\\MaxDepth",
        &[("getMaxDepth", "maxDepth")],
    ),
    (
        "Symfony\\Component\\Serializer\\Attribute\\SerializedName",
        &[("getSerializedName", "serializedName")],
    ),
    (
        "Symfony\\Component\\Serializer\\Attribute\\SerializedPath",
        &[("getSerializedPath", "serializedPath")],
    ),
];

/// Turns `$groups->getGroups()` into `$groups->groups` on a Serializer attribute.
#[derive(Default)]
pub struct SerializerAttributeGetterToProperty {
    class_registry: Option<Arc<Registry>>,
}

impl SerializerAttributeGetterToProperty {
    /// Resolves classes declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        SerializerAttributeGetterToProperty {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for SerializerAttributeGetterToProperty {
    fn name(&self) -> &'static str {
        "serializer-attribute-getter-to-property"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        getters_to_properties(
            context.arena,
            root,
            self.class_registry.as_deref(),
            PROPERTY_BY_GETTER_BY_CLASS,
        );
        true
    }
}

#[cfg(test)]
mod tests {
    use super::SerializerAttributeGetterToProperty;
    use rustor_base::testing::assert_rule;

    #[test]
    fn reads_the_properties_of_serializer_attributes() {
        assert_rule(
            &SerializerAttributeGetterToProperty::default(),
            r#"<?php
use Symfony\Component\Serializer\Attribute\Groups;
use Symfony\Component\Serializer\Attribute\SerializedName;
final class Foo
{
    public function run(Groups $groups, SerializedName $serializedName): array
    {
        return [$groups->getGroups(), $serializedName->getSerializedName()];
    }
}"#,
            r#"<?php
use Symfony\Component\Serializer\Attribute\Groups;
use Symfony\Component\Serializer\Attribute\SerializedName;
final class Foo
{
    public function run(Groups $groups, SerializedName $serializedName): array
    {
        return [$groups->groups, $serializedName->serializedName];
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_getter_of_another_class_untouched() {
        assert_rule(
            &SerializerAttributeGetterToProperty::default(),
            r#"<?php
function run(\ArrayObject $groups)
{
    return $groups->getGroups();
}"#,
            r#"<?php
function run(\ArrayObject $groups)
{
    return $groups->getGroups();
}"#,
        );
    }

    #[test]
    fn leaves_a_getter_another_attribute_lacks_untouched() {
        assert_rule(
            &SerializerAttributeGetterToProperty::default(),
            r#"<?php
use Symfony\Component\Serializer\Attribute\MaxDepth;
function run(MaxDepth $maxDepth)
{
    return $maxDepth->getGroups();
}"#,
            r#"<?php
use Symfony\Component\Serializer\Attribute\MaxDepth;
function run(MaxDepth $maxDepth)
{
    return $maxDepth->getGroups();
}"#,
        );
    }
}
