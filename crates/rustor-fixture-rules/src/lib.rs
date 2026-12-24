//! Ports of the rules Rector's own tests declare in their `Source` directories. They belong to no set and no rule
//! list: only a rector.php naming the test class runs one, as the fixtures of those tests do.

use std::sync::Arc;

use rustor_base::classsignature::Collector;
use rustor_base::rector::Rule;

pub mod add_dependency;
pub mod add_fully_qualified_identifier_docblock;
pub mod add_trait_by_reflection;
pub mod change_last_index1;
pub mod finalize_by_reflection;
pub mod partial_update_test;
pub mod readonly_on_final_by_reflection;
pub mod remove_index1;
pub mod some_attribute_target;

use add_dependency::AddDependency;
use add_fully_qualified_identifier_docblock::AddFullyQualifiedIdentifierDocblock;
use add_trait_by_reflection::AddTraitByReflection;
use change_last_index1::ChangeLastIndex1;
use finalize_by_reflection::FinalizeByReflection;
use partial_update_test::PartialUpdateTest;
use readonly_on_final_by_reflection::ReadonlyOnFinalByReflection;
use remove_index1::RemoveIndex1;
use some_attribute_target::SomeAttributeTarget;

/// The Rector test class of each rule.
const RECTOR_CLASSES: [(&str, &str); 11] = [
    (
        r"Rector\Tests\Issues\ClassReflectionRefresh\Source\AddTraitByReflectionRector",
        "add-trait-by-reflection",
    ),
    (
        r"Rector\Tests\Issues\ClassReflectionRefreshInPlace\Source\AddOtherTraitByReflectionRector",
        "add-other-trait-by-reflection",
    ),
    (
        r"Rector\Tests\Issues\ClassReflectionRefreshOnModifier\Source\FinalizeByReflectionRector",
        "finalize-by-reflection",
    ),
    (
        r"Rector\Tests\Issues\ClassReflectionRefreshOnModifier\Source\ReadonlyOnFinalByReflectionRector",
        "readonly-on-final-by-reflection",
    ),
    (
        r"Rector\Tests\Issues\ImportCopiedPartialName\Source\AddDependencyRector",
        "add-dependency",
    ),
    (
        r"Rector\Tests\Issues\ImportFullyQualifiedIdentifierDocblock\Source\AddFullyQualifiedIdentifierDocblockRector",
        "add-fully-qualified-identifier-docblock",
    ),
    (
        r"Rector\Tests\Issues\InheritedConstructorFromOtherFile\Source\AddConstructorDependencyRector",
        "add-constructor-dependency",
    ),
    (
        r"Rector\Tests\Issues\IndexedStmt\Source\ChangeLastIndex1Rector",
        "change-last-index1",
    ),
    (
        r"Rector\Tests\Issues\IndexedStmt\Source\RemoveIndex1Rector",
        "remove-index1",
    ),
    (
        r"Rector\Tests\Issues\PartialValueDocblockUpdate\Source\PartialUpdateTestRector",
        "partial-update-test",
    ),
    (
        r"Rector\Tests\Issues\PrintStringNowDocUnderAttributeTarget\Source\SomeAttributeTargetRector",
        "some-attribute-target",
    ),
];

/// The rule ported from the Rector test class, named in full.
pub fn rule_name(rector_class: &str) -> Option<&'static str> {
    let rector_class = rector_class.strip_prefix('\\').unwrap_or(rector_class);
    RECTOR_CLASSES
        .iter()
        .find(|(class, _)| *class == rector_class)
        .map(|(_, name)| *name)
}

/// The rule of the name [`rule_name`] gives, with the signatures of the project when it reads them.
pub fn rule(name: &str, signatures: &dyn Fn() -> Arc<Collector>) -> Option<Box<dyn Rule>> {
    Some(match name {
        "add-constructor-dependency" => Box::new(AddDependency::some_service(signatures())),
        "add-dependency" => Box::new(AddDependency::with_collector(signatures())),
        "add-fully-qualified-identifier-docblock" => Box::new(AddFullyQualifiedIdentifierDocblock),
        "add-trait-by-reflection" => Box::new(AddTraitByReflection::some_trait()),
        "add-other-trait-by-reflection" => Box::new(AddTraitByReflection::other_trait()),
        "finalize-by-reflection" => Box::new(FinalizeByReflection),
        "partial-update-test" => Box::new(PartialUpdateTest),
        "readonly-on-final-by-reflection" => Box::new(ReadonlyOnFinalByReflection),
        "change-last-index1" => Box::new(ChangeLastIndex1),
        "remove-index1" => Box::new(RemoveIndex1),
        "some-attribute-target" => Box::new(SomeAttributeTarget),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{RECTOR_CLASSES, rule, rule_name};
    use rustor_base::classsignature::Collector;

    #[test]
    fn builds_the_rule_of_every_rector_class() {
        for (class, name) in RECTOR_CLASSES {
            assert_eq!(rule_name(class), Some(name));
            let built = rule(name, &|| Arc::new(Collector::new()));
            assert_eq!(built.map(|rule| rule.name()), Some(name));
        }
    }

    #[test]
    fn knows_a_class_by_its_full_name_only() {
        assert_eq!(rule_name("RemoveIndex1Rector"), None);
        assert_eq!(rule_name(r"App\Rector\RemoveIndex1Rector"), None);
    }
}
