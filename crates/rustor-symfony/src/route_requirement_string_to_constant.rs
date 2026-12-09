//! Replaces a regex string in the requirements of a #[Route] with the Requirement constant Symfony 6.1 ships for it.

use php_parser::ast::{Attribute, ExprArray, Node};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token, set_leading_trivia};
use rustor_base::rule::internal::phpstring;
use rustor_base::rule::internal::symfony::{class_constant, is_class_name};

const REQUIREMENT_CLASS: &str = "Symfony\\Component\\Routing\\Requirement\\Requirement";

const ROUTE_ATTRIBUTES: &[&str] = &[
    "Symfony\\Component\\Routing\\Attribute\\Route",
    "Symfony\\Component\\Routing\\Annotation\\Route",
];

/// The Requirement constant of a value, as of Symfony 6.1, the version the rule targets; POSITIVE_INT, UUID_V7 and
/// UUID_V8 came in 6.2.
fn constant_name(value: &[u8]) -> Option<&'static str> {
    let name = match value {
        b"[A-Za-z0-9]+(?:-[A-Za-z0-9]+)*" => "ASCII_SLUG",
        b".+" => "CATCH_ALL",
        b"[0-9]{4}-(?:0[1-9]|1[012])-(?:0[1-9]|[12][0-9]|(?<!02-)3[01])" => "DATE_YMD",
        b"[0-9]+" => "DIGITS",
        b"[0-9A-HJKMNP-TV-Z]{26}" => "UID_BASE32",
        b"[1-9A-HJ-NP-Za-km-z]{22}" => "UID_BASE58",
        b"[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}" => "UID_RFC4122",
        b"[0-7][0-9A-HJKMNP-TV-Z]{25}" => "ULID",
        b"[0-9a-f]{8}-[0-9a-f]{4}-[1-6][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}" => "UUID",
        b"[0-9a-f]{8}-[0-9a-f]{4}-1[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}" => "UUID_V1",
        b"[0-9a-f]{8}-[0-9a-f]{4}-3[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}" => "UUID_V3",
        b"[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}" => "UUID_V4",
        b"[0-9a-f]{8}-[0-9a-f]{4}-5[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}" => "UUID_V5",
        b"[0-9a-f]{8}-[0-9a-f]{4}-6[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}" => "UUID_V6",
        _ => return None,
    };
    Some(name)
}

/// Turns `requirements: ['id' => '[0-9]+']` of a #[Route] into `requirements: ['id' => Requirement::DIGITS]`.
pub struct RouteRequirementStringToConstant;

impl Rule for RouteRequirementStringToConstant {
    fn name(&self) -> &'static str {
        "route-requirement-string-to-constant"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::Attribute(attribute) = node else {
                return true;
            };
            let is_route = attribute
                .name
                .as_ref()
                .is_some_and(|name| ROUTE_ATTRIBUTES.iter().any(|route| is_class_name(name, route)));
            if !is_route {
                return true;
            }
            let Some(requirements) = requirements_array(attribute) else {
                return true;
            };
            for item in requirements.items.iter_mut().flatten() {
                let Node::ExprArrayItem(item) = item else {
                    continue;
                };
                let Some(Node::ScalarString(scalar)) = item.val.as_ref() else {
                    continue;
                };
                let Some((value, _)) = phpstring::decode(scalar.value.unwrap_or_default()) else {
                    continue;
                };
                let Some(constant) = constant_name(&value) else {
                    continue;
                };
                let trivia = item
                    .val
                    .as_ref()
                    .and_then(leading_token)
                    .and_then(|token| token.free_floating);
                let mut fetch = class_constant(arena, REQUIREMENT_CLASS, constant);
                set_leading_trivia(arena, &mut fetch, trivia);
                item.val = Some(fetch);
                changed = true;
            }
            true
        });
        changed
    }
}

/// The array literal passed as the named requirements argument.
fn requirements_array<'t, 'a>(attribute: &'t mut Attribute<'a>) -> Option<&'t mut ExprArray<'a>> {
    for argument in attribute.args.iter_mut().flatten() {
        let Node::Argument(argument) = argument else {
            continue;
        };
        if !matches!(argument.name.as_ref(), Some(name @ Node::Identifier(_)) if identifier_name(Some(name)) == Some("requirements"))
        {
            continue;
        }
        return match argument.expr.as_mut() {
            Some(Node::ExprArray(array)) => Some(array),
            _ => None,
        };
    }
    None
}

#[cfg(test)]
mod tests {
    use super::RouteRequirementStringToConstant;
    use rustor_base::testing::assert_rule;

    #[test]
    fn replaces_a_uuid_v4_requirement_with_its_constant() {
        assert_rule(
            &RouteRequirementStringToConstant,
            r#"<?php
use Symfony\Component\Routing\Attribute\Route;

final class UuidRequirement
{
    #[Route('/detail/{id}', requirements: [
        'id' => '[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}',
    ])]
    public function detail()
    {
    }
}"#,
            r#"<?php
use Symfony\Component\Routing\Attribute\Route;

final class UuidRequirement
{
    #[Route('/detail/{id}', requirements: [
        'id' => \Symfony\Component\Routing\Requirement\Requirement::UUID_V4,
    ])]
    public function detail()
    {
    }
}"#,
        );
    }

    #[test]
    fn replaces_a_digits_requirement_of_the_annotation_class() {
        assert_rule(
            &RouteRequirementStringToConstant,
            r#"<?php
use Symfony\Component\Routing\Annotation\Route;

final class DigitsRequirement
{
    #[Route('/detail/{id}', requirements: ['id' => '[0-9]+'])]
    public function detail()
    {
    }
}"#,
            r#"<?php
use Symfony\Component\Routing\Annotation\Route;

final class DigitsRequirement
{
    #[Route('/detail/{id}', requirements: ['id' => \Symfony\Component\Routing\Requirement\Requirement::DIGITS])]
    public function detail()
    {
    }
}"#,
        );
    }

    #[test]
    fn replaces_a_6_1_uuid_requirement_with_its_constant() {
        assert_rule(
            &RouteRequirementStringToConstant,
            r#"<?php
use Symfony\Component\Routing\Attribute\Route;

final class AnyUuidRequirement
{
    #[Route('/detail/{id}', requirements: ['id' => '[0-9a-f]{8}-[0-9a-f]{4}-[1-6][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}'])]
    public function detail()
    {
    }
}"#,
            r#"<?php
use Symfony\Component\Routing\Attribute\Route;

final class AnyUuidRequirement
{
    #[Route('/detail/{id}', requirements: ['id' => \Symfony\Component\Routing\Requirement\Requirement::UUID])]
    public function detail()
    {
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_positive_int_requirement_untouched_its_constant_came_in_6_2() {
        let source = r#"<?php
use Symfony\Component\Routing\Attribute\Route;

final class PositiveIntRequirement
{
    #[Route('/detail/{id}', requirements: ['id' => '[1-9][0-9]*'])]
    public function detail()
    {
    }
}"#;
        assert_rule(&RouteRequirementStringToConstant, source, source);
    }

    #[test]
    fn leaves_an_unknown_requirement_untouched() {
        let source = r#"<?php
use Symfony\Component\Routing\Attribute\Route;

final class SkipUnknownRequirement
{
    #[Route('/detail/{slug}', requirements: [
        'slug' => '[a-z]{3}',
    ])]
    public function detail()
    {
    }
}"#;
        assert_rule(&RouteRequirementStringToConstant, source, source);
    }

    #[test]
    fn leaves_another_attribute_untouched() {
        let source = r#"<?php
final class SkipOtherAttribute
{
    #[Other(requirements: ['id' => '[0-9]+'])]
    public function detail()
    {
    }
}"#;
        assert_rule(&RouteRequirementStringToConstant, source, source);
    }
}
