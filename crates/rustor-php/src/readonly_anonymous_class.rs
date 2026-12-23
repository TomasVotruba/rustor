//! Turns an anonymous class whose properties are all readonly into a `new
//! readonly class`, dropping the per-member modifiers the class modifier makes
//! redundant. Requires PHP 8.3+. A parent must be a project class declared
//! readonly; a class carrying #[AllowDynamicProperties] stays.

use std::sync::Arc;

use php_parser::ast::{Node, StmtClass};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::{self, token_text};
use rustor_base::rule::internal::readonlymembers;

/// Marks an all-readonly anonymous class `readonly`.
#[derive(Default)]
pub struct ReadonlyAnonymousClass {
    php_version: Option<Version>,
    collector: Option<Arc<Collector>>,
}

impl ReadonlyAnonymousClass {
    pub fn with_version(php_version: Option<Version>) -> Self {
        ReadonlyAnonymousClass {
            php_version,
            collector: None,
        }
    }

    /// Also reads whether a parent declared in another file is readonly.
    pub fn with_collector(php_version: Option<Version>, collector: Arc<Collector>) -> Self {
        ReadonlyAnonymousClass {
            php_version,
            collector: Some(collector),
        }
    }

    fn readonly_parent(&self, class: &StmtClass<'_>) -> bool {
        let (Some(collector), Some(extends)) = (self.collector.as_deref(), class.extends.as_ref()) else {
            return false;
        };
        resolved_name(extends).is_some_and(|parent| collector.is_readonly_class(parent))
    }
}

impl Rule for ReadonlyAnonymousClass {
    fn name(&self) -> &'static str {
        "readonly-anonymous-class"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["readonly", "__construct"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 3)))
        {
            return false;
        }

        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            let Node::ExprNew(new_expr) = node else {
                return true;
            };
            let Some(Node::StmtClass(class)) = new_expr.class.as_mut() else {
                return true;
            };
            if class.name.is_some() || allows_dynamic_properties(class) {
                return true;
            }
            if class.extends.is_some() && !self.readonly_parent(class) {
                return true;
            }
            if readonlymembers::members_below_readonly_parent(class) {
                readonlymembers::make_readonly(arena, class);
                changed = true;
            }
            true
        });
        changed
    }
}

/// Whether the class carries #[AllowDynamicProperties].
fn allows_dynamic_properties(class: &StmtClass<'_>) -> bool {
    class.attr_groups.iter().flatten().any(|group| {
        let Node::AttributeGroup(group) = group else {
            return false;
        };
        group.attrs.iter().flatten().any(|attribute| {
            let Node::Attribute(attribute) = attribute else {
                return false;
            };
            attribute.name.as_ref().is_some_and(|name| {
                let text = token_text(name);
                text.strip_prefix('\\')
                    .unwrap_or(&text)
                    .eq_ignore_ascii_case("AllowDynamicProperties")
            })
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{assert_rule, with_root};

    fn check(source: &str, expected: &str) {
        let mut collector = Collector::new();
        with_root(source, |_, root| collector.collect(root));
        assert_rule(
            &ReadonlyAnonymousClass::with_collector(None, Arc::new(collector)),
            source,
            expected,
        );
    }

    #[test]
    fn marks_a_class_extending_a_readonly_parent() {
        check(
            r#"<?php
readonly abstract class Frozen {}
new class() extends Frozen
{
    private readonly string $name;
};"#,
            r#"<?php
readonly abstract class Frozen {}
new readonly class() extends Frozen
{
    private string $name;
};"#,
        );
    }

    #[test]
    fn keeps_a_class_extending_a_parent_not_readonly() {
        check(
            r#"<?php
abstract class Open {}
new class() extends Open
{
    private readonly string $name;
};"#,
            r#"<?php
abstract class Open {}
new class() extends Open
{
    private readonly string $name;
};"#,
        );
    }

    #[test]
    fn marks_a_class_with_a_readonly_property() {
        check(
            r#"<?php
new class()
{
   private readonly string $name;
};"#,
            r#"<?php
new readonly class()
{
   private string $name;
};"#,
        );
    }

    #[test]
    fn marks_a_parenthesized_class() {
        check(
            r#"<?php
(new class()
{
   private readonly string $name;
});"#,
            r#"<?php
(new readonly class()
{
   private string $name;
});"#,
        );
    }

    #[test]
    fn marks_a_class_with_readonly_promoted_properties() {
        check(
            r#"<?php
$object = new class(4) {
    public function __construct(
        private readonly int $attempts,
        protected readonly string $name,
    ) {}
};"#,
            r#"<?php
$object = new readonly class(4) {
    public function __construct(
        private int $attempts,
        protected string $name,
    ) {}
};"#,
        );
    }

    #[test]
    fn moves_the_indentation_of_a_leading_readonly() {
        check(
            r#"<?php
new class {
    readonly private string $name;
};"#,
            r#"<?php
new readonly class {
    private string $name;
};"#,
        );
    }

    #[test]
    fn keeps_a_sole_readonly_property_declared() {
        check(
            r#"<?php
new class {
    readonly string $name;
};"#,
            r#"<?php
new readonly class {
    public string $name;
};"#,
        );
    }

    #[test]
    fn keeps_a_sole_readonly_parameter_promoted() {
        check(
            r#"<?php new class(1) { public function __construct(readonly int $id) {} };"#,
            r#"<?php new readonly class(1) { public function __construct(public int $id) {} };"#,
        );
    }

    #[test]
    fn accepts_a_read_of_a_declared_property() {
        check(
            r#"<?php new class(1) { public function __construct(private readonly int $id) {} public function id(): int { return $this->id; } };"#,
            r#"<?php new readonly class(1) { public function __construct(private int $id) {} public function id(): int { return $this->id; } };"#,
        );
    }

    #[test]
    fn leaves_a_writable_property_untouched() {
        check(
            r#"<?php new class { private string $name; };"#,
            r#"<?php new class { private string $name; };"#,
        );
    }

    #[test]
    fn leaves_a_writable_promoted_property_untouched() {
        check(
            r#"<?php new class(1) { public function __construct(private readonly int $id, private int $count) {} };"#,
            r#"<?php new class(1) { public function __construct(private readonly int $id, private int $count) {} };"#,
        );
    }

    #[test]
    fn leaves_an_untyped_constructor_parameter_untouched() {
        check(
            r#"<?php new class(1) { private readonly int $id; public function __construct($id) { $this->id = $id; } };"#,
            r#"<?php new class(1) { private readonly int $id; public function __construct($id) { $this->id = $id; } };"#,
        );
    }

    #[test]
    fn leaves_a_class_without_properties_untouched() {
        check(
            r#"<?php new class { public function run() {} };"#,
            r#"<?php new class { public function run() {} };"#,
        );
    }

    #[test]
    fn marks_a_class_with_an_attribute() {
        check(
            r#"<?php new #[Tries(5)] class(4) { public function __construct(private readonly int $attempts) {} };"#,
            r#"<?php new #[Tries(5)] readonly class(4) { public function __construct(private int $attempts) {} };"#,
        );
    }

    #[test]
    fn leaves_a_class_allowing_dynamic_properties_untouched() {
        check(
            r#"<?php new #[\AllowDynamicProperties] class(4) { public function __construct(private readonly int $attempts) {} };"#,
            r#"<?php new #[\AllowDynamicProperties] class(4) { public function __construct(private readonly int $attempts) {} };"#,
        );
    }

    #[test]
    fn leaves_a_class_with_a_parent_untouched() {
        check(
            r#"<?php new class() extends ParentAlreadyReadonly { private readonly string $name; };"#,
            r#"<?php new class() extends ParentAlreadyReadonly { private readonly string $name; };"#,
        );
    }

    #[test]
    fn leaves_a_class_using_a_trait_untouched() {
        check(
            r#"<?php new class { use SomeTrait; private readonly string $name; };"#,
            r#"<?php new class { use SomeTrait; private readonly string $name; };"#,
        );
    }

    #[test]
    fn leaves_a_class_writing_a_dynamic_property_untouched() {
        check(
            r#"<?php new class { private readonly string $name; public function run() { $this->other = 1; } };"#,
            r#"<?php new class { private readonly string $name; public function run() { $this->other = 1; } };"#,
        );
    }

    #[test]
    fn leaves_an_already_readonly_class_untouched() {
        check(
            r#"<?php new readonly class { private string $name; };"#,
            r#"<?php new readonly class { private string $name; };"#,
        );
    }

    #[test]
    fn leaves_a_named_class_untouched() {
        check(
            r#"<?php final class SkipNamedClass { private readonly string $name; }"#,
            r#"<?php final class SkipNamedClass { private readonly string $name; }"#,
        );
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php new class { private readonly string $name; };";
        assert_rule(
            &ReadonlyAnonymousClass::with_version(Some(Version::new(8, 2))),
            source,
            source,
        );
    }
}
