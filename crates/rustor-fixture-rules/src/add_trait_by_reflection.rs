//! Adds a trait to every class that does not use it yet, as the AddTraitByReflectionRector and
//! AddOtherTraitByReflectionRector of Rector's class reflection refresh tests do.

use php_parser::ast::{Node, StmtClass, Vec};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classmember::parse_members;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::symfony::member_indent;

const SOME_TRAIT: &str = r"Rector\Tests\Issues\ClassReflectionRefresh\Source\SomeTrait";
const OTHER_TRAIT: &str = r"Rector\Tests\Issues\ClassReflectionRefreshInPlace\Source\OtherTrait";

/// Adds `use \Trait;` as the first member of a class not using the trait.
pub struct AddTraitByReflection {
    name: &'static str,
    trait_name: &'static str,
}

impl AddTraitByReflection {
    pub fn some_trait() -> Self {
        AddTraitByReflection {
            name: "add-trait-by-reflection",
            trait_name: SOME_TRAIT,
        }
    }

    pub fn other_trait() -> Self {
        AddTraitByReflection {
            name: "add-other-trait-by-reflection",
            trait_name: OTHER_TRAIT,
        }
    }

    fn uses_trait(&self, class: &StmtClass<'_>) -> bool {
        class.stmts.iter().flatten().any(|statement| {
            let Node::StmtTraitUse(trait_use) = statement else {
                return false;
            };
            trait_use.traits.iter().flatten().any(|name| {
                resolved_name(name).is_some_and(|resolved| {
                    resolved
                        .strip_prefix('\\')
                        .unwrap_or(resolved)
                        .eq_ignore_ascii_case(self.trait_name)
                })
            })
        })
    }
}

impl Rule for AddTraitByReflection {
    fn name(&self) -> &'static str {
        self.name
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            if self.uses_trait(class) {
                return true;
            }
            let code = format!("\n{}use \\{};", member_indent(class), self.trait_name);
            let Some(trait_use) = parse_members(arena, &code).and_then(|mut members| members.pop()) else {
                return true;
            };
            class
                .stmts
                .get_or_insert_with(|| Vec::new_in(arena))
                .insert(0, trait_use);
            changed = true;
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::AddTraitByReflection;
    use rustor_base::rector::Rule;
    use rustor_base::testing::{apply_and_print, assert_rule};

    #[test]
    fn adds_the_trait_once() {
        assert_rule(
            &AddTraitByReflection::some_trait(),
            "<?php\nnamespace App;\n\nfinal class AddTraitOnce\n{\n    public function run()\n    {\n    }\n}\n",
            "<?php\nnamespace App;\n\nfinal class AddTraitOnce\n{\n    use \\Rector\\Tests\\Issues\\ClassReflectionRefresh\\Source\\SomeTrait;\n    public function run()\n    {\n    }\n}\n",
        );
    }

    #[test]
    fn adds_the_trait_to_a_class_with_an_imported_parent() {
        assert_rule(
            &AddTraitByReflection::some_trait(),
            "<?php\nnamespace App;\n\nuse App\\Source\\SomeParentClass;\n\nfinal class Child extends SomeParentClass\n{\n    public function run(): SomeParentClass\n    {\n        return $this;\n    }\n}\n",
            "<?php\nnamespace App;\n\nuse App\\Source\\SomeParentClass;\n\nfinal class Child extends SomeParentClass\n{\n    use \\Rector\\Tests\\Issues\\ClassReflectionRefresh\\Source\\SomeTrait;\n    public function run(): SomeParentClass\n    {\n        return $this;\n    }\n}\n",
        );
    }

    #[test]
    fn skips_a_class_using_the_imported_trait() {
        let source = "<?php\nnamespace App;\n\nuse Rector\\Tests\\Issues\\ClassReflectionRefresh\\Source\\SomeTrait;\n\nfinal class SkipAlreadyUsedImportedTrait\n{\n    use SomeTrait;\n}\n";
        assert_rule(&AddTraitByReflection::some_trait(), source, source);
    }

    #[test]
    fn sees_the_trait_the_rule_before_added() {
        let source = "<?php\nfinal class AddBothTraitsOnce\n{\n    public function run()\n    {\n    }\n}\n";
        let rules: [&dyn Rule; 4] = [
            &AddTraitByReflection::some_trait(),
            &AddTraitByReflection::other_trait(),
            &AddTraitByReflection::some_trait(),
            &AddTraitByReflection::other_trait(),
        ];
        let mut printed = source.to_string();
        for rule in rules {
            printed = apply_and_print(rule, &printed);
        }
        assert_eq!(
            printed,
            "<?php\nfinal class AddBothTraitsOnce\n{\n    use \\Rector\\Tests\\Issues\\ClassReflectionRefreshInPlace\\Source\\OtherTrait;\n    use \\Rector\\Tests\\Issues\\ClassReflectionRefresh\\Source\\SomeTrait;\n    public function run()\n    {\n    }\n}\n"
        );
    }
}
