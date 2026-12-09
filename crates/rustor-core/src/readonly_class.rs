//! Turns a final class whose properties are all readonly into a `final
//! readonly class`, dropping the per-member modifiers the class modifier makes
//! redundant. Requires PHP 8.2+. With a registry a non-final class nothing
//! extends collapses too, and with a collector so does a class extending a
//! scanned readonly class.

use std::sync::Arc;

use php_parser::ast::{Node, StmtClass};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::name_text;
use rustor_base::rule::internal::nodewalk;
use rustor_base::rule::internal::readonlymembers::{self, has_modifier, is_constructor};

const ALLOW_DYNAMIC_PROPERTIES: &str = "AllowDynamicProperties";

/// Marks an all-readonly final class `readonly`.
#[derive(Default)]
pub struct ReadonlyClass {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
    collector: Option<Arc<Collector>>,
}

impl ReadonlyClass {
    pub fn new() -> Self {
        ReadonlyClass::default()
    }

    pub fn with_version(php_version: Option<Version>) -> Self {
        ReadonlyClass {
            php_version,
            ..Default::default()
        }
    }

    /// Also collapses a non-final class the registry proves nothing extends,
    /// or one whose parent the collector knows is readonly.
    pub fn with_registry(
        php_version: Option<Version>,
        class_registry: Arc<Registry>,
        collector: Option<Arc<Collector>>,
    ) -> Self {
        ReadonlyClass {
            php_version,
            class_registry: Some(class_registry),
            collector,
        }
    }

    /// Whether the class is final, or - with a registry - a unique,
    /// non-abstract class no collected class extends.
    fn cannot_be_extended(&self, class: &StmtClass<'_>) -> bool {
        if has_modifier(class.modifiers.as_deref(), "final") {
            return true;
        }
        let Some(class_registry) = self.class_registry.as_deref() else {
            return false;
        };
        if has_modifier(class.modifiers.as_deref(), "abstract") {
            return false;
        }
        let Some(class_fqn) = attributes_resolved_name(&class.attributes) else {
            return false;
        };
        class_registry.is_unique(class_fqn) && !class_registry.is_extended(class_fqn)
    }

    /// Whether the class extends a readonly class, which PHP only allows a
    /// readonly class to do.
    fn extends_readonly(&self, class: &StmtClass<'_>) -> bool {
        let (Some(collector), Some(extends)) = (self.collector.as_deref(), class.extends.as_ref()) else {
            return false;
        };
        resolved_name(extends).is_some_and(|parent_fqn| collector.is_readonly_class(parent_fqn))
    }
}

impl Rule for ReadonlyClass {
    fn name(&self) -> &'static str {
        "readonly-class"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 2)))
        {
            return false;
        }
        // an aliased import could hide #[AllowDynamicProperties] under another name
        if imports_allow_dynamic_properties(root) {
            return false;
        }

        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            if class.name.is_none() || allows_dynamic_properties(class) {
                return true;
            }
            let eligible = if self.extends_readonly(class) {
                child_members(class)
            } else if self.cannot_be_extended(class) {
                // a class with children forces them all to be readonly too
                readonlymembers::members(class)
            } else {
                false
            };
            if eligible {
                readonlymembers::make_readonly(arena, class);
                changed = true;
            }
            true
        });
        changed
    }
}

/// Whether a class extending a readonly class has every property and promoted
/// parameter already typed and readonly, and no trait bringing in more.
fn child_members(class: &StmtClass<'_>) -> bool {
    if has_modifier(class.modifiers.as_deref(), "readonly") {
        return false;
    }
    for statement in class.stmts.iter().flatten() {
        match statement {
            Node::StmtTraitUse(_) => return false,
            Node::StmtPropertyList(member) => {
                if member.r#type.is_none()
                    || member.hooks.is_some()
                    || !has_modifier(member.modifiers.as_deref(), "readonly")
                {
                    return false;
                }
            }
            Node::StmtClassMethod(member) if is_constructor(member) => {
                for parameter in member.params.iter().flatten() {
                    let Node::Parameter(parameter) = parameter else {
                        return false;
                    };
                    if parameter.modifiers.as_deref().unwrap_or_default().is_empty() {
                        continue;
                    }
                    if parameter.r#type.is_none()
                        || parameter.hooks.is_some()
                        || !has_modifier(parameter.modifiers.as_deref(), "readonly")
                    {
                        return false;
                    }
                }
            }
            _ => {}
        }
    }
    true
}

fn allows_dynamic_properties(class: &StmtClass<'_>) -> bool {
    class.attr_groups.iter().flatten().any(|group| {
        let Node::AttributeGroup(group) = group else {
            return true;
        };
        group.attrs.iter().flatten().any(|attribute| {
            let Node::Attribute(attribute) = attribute else {
                return true;
            };
            last_name_part(attribute.name.as_ref()).eq_ignore_ascii_case(ALLOW_DYNAMIC_PROPERTIES)
        })
    })
}

fn imports_allow_dynamic_properties(root: &Node<'_>) -> bool {
    let mut found = false;
    nodewalk::inspect(root, &mut |node| {
        if found {
            return false;
        }
        if let Node::StmtUse(use_node) = node
            && last_name_part(use_node.r#use.as_ref()).eq_ignore_ascii_case(ALLOW_DYNAMIC_PROPERTIES)
        {
            found = true;
        }
        !found
    });
    found
}

/// The final segment of a name, or "" for anything else.
fn last_name_part(name: Option<&Node<'_>>) -> String {
    let text = name.map(name_text).unwrap_or_default();
    text.rsplit('\\').next().unwrap_or_default().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{assert_rule, with_root};

    #[test]
    fn marks_a_final_class_with_a_readonly_property() {
        assert_rule(
            &ReadonlyClass::new(),
            r#"<?php
final class Name
{
    private readonly string $name;
}"#,
            r#"<?php
final readonly class Name
{
    private string $name;
}"#,
        );
    }

    #[test]
    fn marks_a_final_class_with_readonly_promoted_properties() {
        assert_rule(
            &ReadonlyClass::new(),
            r#"<?php
final class Name
{
    public function __construct(
        private readonly int $attempts,
        protected readonly string $name,
    ) {}
}"#,
            r#"<?php
final readonly class Name
{
    public function __construct(
        private int $attempts,
        protected string $name,
    ) {}
}"#,
        );
    }

    #[test]
    fn keeps_a_sole_readonly_property_declared() {
        assert_rule(
            &ReadonlyClass::new(),
            r#"<?php
final class Name {
    readonly string $name;
}"#,
            r#"<?php
final readonly class Name {
    public string $name;
}"#,
        );
    }

    #[test]
    fn keeps_an_unrelated_attribute() {
        assert_rule(
            &ReadonlyClass::new(),
            r#"<?php
#[Entity]
final class Name { private readonly string $name; }"#,
            r#"<?php
#[Entity]
final readonly class Name { private string $name; }"#,
        );
    }

    #[test]
    fn accepts_a_read_of_a_declared_property() {
        assert_rule(
            &ReadonlyClass::new(),
            r#"<?php final class Name { public function __construct(private readonly int $id) {} public function id(): int { return $this->id; } }"#,
            r#"<?php final readonly class Name { public function __construct(private int $id) {} public function id(): int { return $this->id; } }"#,
        );
    }

    #[test]
    fn leaves_a_non_final_class_untouched() {
        assert_rule(
            &ReadonlyClass::new(),
            r#"<?php class Name { private readonly string $name; }"#,
            r#"<?php class Name { private readonly string $name; }"#,
        );
    }

    #[test]
    fn leaves_an_abstract_class_untouched() {
        assert_rule(
            &ReadonlyClass::new(),
            r#"<?php abstract class Name { private readonly string $name; }"#,
            r#"<?php abstract class Name { private readonly string $name; }"#,
        );
    }

    #[test]
    fn leaves_a_class_with_a_parent_untouched() {
        assert_rule(
            &ReadonlyClass::new(),
            r#"<?php final class Name extends Base { private readonly string $name; }"#,
            r#"<?php final class Name extends Base { private readonly string $name; }"#,
        );
    }

    #[test]
    fn leaves_an_already_readonly_class_untouched() {
        assert_rule(
            &ReadonlyClass::new(),
            r#"<?php final readonly class Name { private string $name; }"#,
            r#"<?php final readonly class Name { private string $name; }"#,
        );
    }

    #[test]
    fn leaves_a_writable_property_untouched() {
        assert_rule(
            &ReadonlyClass::new(),
            r#"<?php final class Name { private readonly string $name; private string $other; }"#,
            r#"<?php final class Name { private readonly string $name; private string $other; }"#,
        );
    }

    #[test]
    fn leaves_a_writable_promoted_property_untouched() {
        assert_rule(
            &ReadonlyClass::new(),
            r#"<?php final class Name { public function __construct(private readonly int $id, private string $name) {} }"#,
            r#"<?php final class Name { public function __construct(private readonly int $id, private string $name) {} }"#,
        );
    }

    #[test]
    fn leaves_a_static_property_untouched() {
        assert_rule(
            &ReadonlyClass::new(),
            r#"<?php final class Name { private static string $name; }"#,
            r#"<?php final class Name { private static string $name; }"#,
        );
    }

    #[test]
    fn leaves_an_untyped_constructor_parameter_untouched() {
        assert_rule(
            &ReadonlyClass::new(),
            r#"<?php final class Name { public function __construct(private readonly int $id, $other) {} }"#,
            r#"<?php final class Name { public function __construct(private readonly int $id, $other) {} }"#,
        );
    }

    #[test]
    fn leaves_a_class_without_properties_untouched() {
        assert_rule(
            &ReadonlyClass::new(),
            r#"<?php final class Name { public function run() {} }"#,
            r#"<?php final class Name { public function run() {} }"#,
        );
    }

    #[test]
    fn leaves_a_class_using_a_trait_untouched() {
        assert_rule(
            &ReadonlyClass::new(),
            r#"<?php final class Name { use Named; private readonly string $name; }"#,
            r#"<?php final class Name { use Named; private readonly string $name; }"#,
        );
    }

    #[test]
    fn leaves_a_dynamic_property_write_untouched() {
        assert_rule(
            &ReadonlyClass::new(),
            r#"<?php final class Name { private readonly string $name; public function run() { $this->other = 1; } }"#,
            r#"<?php final class Name { private readonly string $name; public function run() { $this->other = 1; } }"#,
        );
    }

    #[test]
    fn leaves_a_class_allowing_dynamic_properties_untouched() {
        assert_rule(
            &ReadonlyClass::new(),
            r#"<?php #[\AllowDynamicProperties] final class Name { private readonly string $name; }"#,
            r#"<?php #[\AllowDynamicProperties] final class Name { private readonly string $name; }"#,
        );
    }

    #[test]
    fn leaves_a_file_aliasing_allowdynamicproperties_untouched() {
        assert_rule(
            &ReadonlyClass::new(),
            r#"<?php use AllowDynamicProperties as Dynamic; #[Dynamic] final class Name { private readonly string $name; }"#,
            r#"<?php use AllowDynamicProperties as Dynamic; #[Dynamic] final class Name { private readonly string $name; }"#,
        );
    }

    #[test]
    fn leaves_an_anonymous_class_untouched() {
        assert_rule(
            &ReadonlyClass::new(),
            r#"<?php new class { private readonly string $name; };"#,
            r#"<?php new class { private readonly string $name; };"#,
        );
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php final class Name { private readonly string $name; }";
        assert_rule(&ReadonlyClass::with_version(Some(Version::new(8, 1))), source, source);
    }

    fn check_with_registry(source: &str, expected: &str) {
        let mut registry = Registry::new();
        with_root(source, |_, root| registry.collect(root));
        assert_rule(
            &ReadonlyClass::with_registry(Some(Version::new(8, 2)), Arc::new(registry), None),
            source,
            expected,
        );
    }

    #[test]
    fn registry_collapses_a_non_final_class_nothing_extends() {
        check_with_registry(
            r#"<?php
class Money
{
    public function __construct(private readonly int $amount)
    {
    }
}"#,
            r#"<?php
readonly class Money
{
    public function __construct(private int $amount)
    {
    }
}"#,
        );
    }

    #[test]
    fn registry_leaves_a_non_final_class_with_a_subclass_untouched() {
        check_with_registry(
            r#"<?php
class Money
{
    public function __construct(private readonly int $amount)
    {
    }
}

final class Cash extends Money
{
}"#,
            r#"<?php
class Money
{
    public function __construct(private readonly int $amount)
    {
    }
}

final class Cash extends Money
{
}"#,
        );
    }

    #[test]
    fn registry_leaves_an_abstract_class_untouched() {
        check_with_registry(
            r#"<?php
abstract class Money
{
    public function __construct(private readonly int $amount)
    {
    }
}"#,
            r#"<?php
abstract class Money
{
    public function __construct(private readonly int $amount)
    {
    }
}"#,
        );
    }

    #[test]
    fn collapses_child_of_readonly_parent() {
        let mut collector = Collector::new();
        with_root(
            "<?php\nnamespace App;\nreadonly abstract class Frozen\n{\n}",
            |_, root| collector.collect(root),
        );
        assert_rule(
            &ReadonlyClass::with_registry(
                Some(Version::new(8, 2)),
                Arc::new(Registry::new()),
                Some(Arc::new(collector)),
            ),
            "<?php\nnamespace App;\nclass Child extends Frozen\n{\n}\nclass Other extends Open\n{\n}",
            "<?php\nnamespace App;\nreadonly class Child extends Frozen\n{\n}\nclass Other extends Open\n{\n}",
        );
    }
}
