//! Turns a final class whose properties are all readonly into a `final
//! readonly class`, dropping the per-member modifiers the class modifier makes
//! redundant. Requires PHP 8.2+. With a collector a class extending a scanned
//! readonly class collapses too, any other non-final class stays, as in Rector.

use std::sync::Arc;

use php_parser::ast::{Node, StmtClass};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::memberaccess;
use rustor_base::rule::internal::nodeutil::name_text;
use rustor_base::rule::internal::nodewalk;
use rustor_base::rule::internal::readonlymembers::{self, has_modifier, is_constructor};

const ALLOW_DYNAMIC_PROPERTIES: &str = "AllowDynamicProperties";

/// Marks an all-readonly final class `readonly`.
#[derive(Default)]
pub struct ReadonlyClass {
    php_version: Option<Version>,
    collector: Option<Arc<Collector>>,
    member_collector: Option<Arc<memberaccess::Collector>>,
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

    /// Also collapses a class whose parent the collector knows is readonly.
    pub fn with_collector(php_version: Option<Version>, collector: Arc<Collector>) -> Self {
        ReadonlyClass {
            php_version,
            collector: Some(collector),
            ..Default::default()
        }
    }

    /// Sees the traits declared in other files.
    pub fn with_member_collector(mut self, member_collector: Arc<memberaccess::Collector>) -> Self {
        self.member_collector = Some(member_collector);
        self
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

    fn needles(&self) -> &'static [&'static str] {
        &["final", "extends"]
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

        let file_members;
        let member_collector = match self.member_collector.as_deref() {
            Some(member_collector) => member_collector,
            None => {
                let mut collector = memberaccess::Collector::new();
                collector.collect(root);
                file_members = collector;
                &file_members
            }
        };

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
            } else if has_modifier(class.modifiers.as_deref(), "final") {
                // a class with children forces them all to be readonly too
                readonlymembers::members(class, member_collector)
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

    /// Checks a class using Named, declared in another file, turns readonly or stays.
    fn check_with_trait(traits: &str, turns_readonly: bool) {
        let source = "<?php final class Name { use Named; private readonly string $name; }";
        let mut member_collector = memberaccess::Collector::new();
        for collected in [traits, source] {
            with_root(collected, |_, root| member_collector.collect(root));
        }
        let expected = if turns_readonly {
            "<?php final readonly class Name { use Named; private string $name; }"
        } else {
            source
        };
        assert_rule(
            &ReadonlyClass::new().with_member_collector(Arc::new(member_collector)),
            source,
            expected,
        );
    }

    #[test]
    fn marks_a_class_using_a_trait_that_adds_no_property() {
        check_with_trait(
            "<?php trait Named { use Nested; function get() { return $this->name; } } trait Nested { function all() { return get_object_vars($this); } }",
            true,
        );
    }

    #[test]
    fn leaves_a_class_using_a_trait_that_adds_or_reaches_another_property_untouched() {
        for traits in [
            "<?php trait Named { private string $other; }",
            "<?php trait Named { use Nested; } trait Nested { private static $cache; }",
            "<?php trait Named { function set() { $this->other = 1; } }",
            "<?php trait Named { function set($key) { $this->{$key} = 1; } }",
            "<?php trait Named { use Missing; }",
        ] {
            check_with_trait(traits, false);
        }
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

    fn check_with_collector(source: &str, expected: &str) {
        let mut collector = Collector::new();
        with_root(source, |_, root| collector.collect(root));
        assert_rule(
            &ReadonlyClass::with_collector(Some(Version::new(8, 2)), Arc::new(collector)),
            source,
            expected,
        );
    }

    #[test]
    fn leaves_a_non_final_class_nothing_extends_untouched() {
        check_with_collector(
            r#"<?php
class Money
{
    public function __construct(private readonly int $amount)
    {
    }
}"#,
            r#"<?php
class Money
{
    public function __construct(private readonly int $amount)
    {
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_non_final_class_with_a_subclass_untouched() {
        check_with_collector(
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
    fn leaves_a_collected_abstract_class_untouched() {
        check_with_collector(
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
            &ReadonlyClass::with_collector(Some(Version::new(8, 2)), Arc::new(collector)),
            "<?php\nnamespace App;\nclass Child extends Frozen\n{\n}\nclass Other extends Open\n{\n}",
            "<?php\nnamespace App;\nreadonly class Child extends Frozen\n{\n}\nclass Other extends Open\n{\n}",
        );
    }
}
