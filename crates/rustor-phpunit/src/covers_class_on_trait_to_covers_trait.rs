//! Turns `#[CoversClass]` naming a trait into `#[CoversTrait]`, as PHPUnit 12
//! takes only classes in `#[CoversClass]` - port of Rector's
//! CoversClassOnTraitToCoversTraitRector.

use std::sync::Arc;

use php_parser::ast::{Attribute, Node};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::{positional_arguments, string_value};
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, identifier_name};
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token};
use rustor_base::rule::internal::scope::normalize;

const COVERS_CLASS: &str = "PHPUnit\\Framework\\Attributes\\CoversClass";
const COVERS_TRAIT: &str = "PHPUnit\\Framework\\Attributes\\CoversTrait";

/// Turns `#[CoversClass(SomeTrait::class)]` into `#[CoversTrait(SomeTrait::class)]`.
#[derive(Default)]
pub struct CoversClassOnTraitToCoversTrait {
    registry: Option<Arc<Registry>>,
}

impl CoversClassOnTraitToCoversTrait {
    /// Tells a trait from a class by the collected and vendor declarations, a name of neither stays.
    pub fn with_registry(registry: Arc<Registry>) -> Self {
        CoversClassOnTraitToCoversTrait {
            registry: Some(registry),
        }
    }
}

impl Rule for CoversClassOnTraitToCoversTrait {
    fn name(&self) -> &'static str {
        "covers-class-on-trait-to-covers-trait"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let Some(registry) = self.registry.as_deref() else {
            return false;
        };
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::Attribute(attribute) = node
                && covers_trait(attribute, registry)
                && let Some(name) = attribute.name.as_ref()
            {
                let trivia = leading_token(name).and_then(|token| token.free_floating);
                attribute.name = Some(fully_qualified_name(context.arena, COVERS_TRAIT, trivia));
                changed = true;
            }
            true
        });
        changed
    }
}

/// Whether the attribute is a `#[CoversClass]` naming a trait.
fn covers_trait(attribute: &Attribute<'_>, registry: &Registry) -> bool {
    attribute
        .name
        .as_ref()
        .and_then(resolved_name)
        .is_some_and(|name| normalize(name).eq_ignore_ascii_case(COVERS_CLASS))
        && covered_name(attribute).is_some_and(|name| registry.is_trait(&name) == Some(true))
}

/// The name in `SomeTrait::class` or `'App\SomeTrait'`.
fn covered_name(attribute: &Attribute<'_>) -> Option<String> {
    let arguments = positional_arguments(attribute.args.as_deref()?)?;
    match arguments.first()?.expr.as_ref()? {
        Node::ExprClassConstFetch(fetch) => identifier_name(fetch.r#const.as_ref())?
            .eq_ignore_ascii_case("class")
            .then(|| resolved_name(fetch.class.as_ref()?).map(str::to_string))?,
        expr => String::from_utf8(string_value(expr)?).ok(),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::CoversClassOnTraitToCoversTrait;
    use rustor_base::testing::{assert_rule, registry};

    fn assert_attributes(attributes: &str, expected: &str) {
        let rule = CoversClassOnTraitToCoversTrait::with_registry(Arc::new(registry(&[
            "<?php namespace App; trait SomeTrait {} trait AnotherTrait {} class SomeClass {} interface SomeInterface {}",
        ])));
        let file = |attributes: &str| {
            format!(
                "<?php\n\nnamespace Tests;\n\nuse App\\SomeTrait;\nuse PHPUnit\\Framework\\Attributes\\CoversClass;\nuse PHPUnit\\Framework\\TestCase;\n\n{attributes}\nfinal class SomeTest extends TestCase\n{{\n}}\n"
            )
        };
        assert_rule(&rule, &file(attributes), &file(expected));
    }

    #[test]
    fn covers_a_trait() {
        assert_attributes(
            "#[CoversClass(SomeTrait::class)]",
            "#[\\PHPUnit\\Framework\\Attributes\\CoversTrait(SomeTrait::class)]",
        );
        assert_attributes(
            "#[CoversClass('App\\SomeTrait')]",
            "#[\\PHPUnit\\Framework\\Attributes\\CoversTrait('App\\SomeTrait')]",
        );
    }

    #[test]
    fn changes_only_the_trait_among_more_attributes() {
        assert_attributes(
            "#[CoversClass(\\App\\SomeClass::class)]\n#[CoversClass(SomeTrait::class), CoversClass(\\App\\AnotherTrait::class)]",
            "#[CoversClass(\\App\\SomeClass::class)]\n#[\\PHPUnit\\Framework\\Attributes\\CoversTrait(SomeTrait::class), \\PHPUnit\\Framework\\Attributes\\CoversTrait(\\App\\AnotherTrait::class)]",
        );
    }

    #[test]
    fn keeps_the_rest() {
        for attributes in [
            "#[CoversClass(\\App\\SomeClass::class)]",
            "#[CoversClass(\\App\\SomeInterface::class)]",
            "#[CoversClass(\\App\\Unknown::class)]",
            "#[CoversClass(className: SomeTrait::class)]",
            "#[\\PHPUnit\\Framework\\Attributes\\CoversTrait(SomeTrait::class)]",
            "#[\\App\\CoversClass(SomeTrait::class)]",
        ] {
            assert_attributes(attributes, attributes);
        }
    }
}
