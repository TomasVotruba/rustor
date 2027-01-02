//! Narrows a protected property - declared or constructor-promoted - to private
//! inside a final class, dropping any asymmetric `protected(set)` modifier the
//! private property no longer needs. A property stays protected when an
//! ancestor declares it protected or public, and when an ancestor or a used
//! trait touches it by name.

use std::sync::Arc;

use php_parser::ast::{Arena, Node, StmtClass, StmtClassMethod, Vec};
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::memberaccess::{self, Kind};
use rustor_base::rule::internal::methodreturn::file_registry;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::privatize::{has_modifier, privatize, remove_modifiers, visibility};

/// Turns protected properties of a final class private.
#[derive(Default)]
pub struct PrivatizeFinalClassProtectedProperties {
    class_registry: Option<Arc<Registry>>,
    member_collector: Option<Arc<memberaccess::Collector>>,
}

impl PrivatizeFinalClassProtectedProperties {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves parent visibility against project-wide data; the member
    /// collector shows which properties ancestor and trait bodies reach.
    pub fn with_registry(class_registry: Arc<Registry>, member_collector: Arc<memberaccess::Collector>) -> Self {
        PrivatizeFinalClassProtectedProperties {
            class_registry: Some(class_registry),
            member_collector: Some(member_collector),
        }
    }
}

impl Rule for PrivatizeFinalClassProtectedProperties {
    fn name(&self) -> &'static str {
        "privatize-final-class-protected-properties"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let file_wide;
        let class_registry = match self.class_registry.as_deref() {
            Some(class_registry) => class_registry,
            None => {
                file_wide = file_registry(root);
                &file_wide
            }
        };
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
        let privatizer = Privatizer {
            class_registry,
            member_collector,
        };
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClass(class) = node {
                changed |= privatizer.privatize_class(arena, class);
            }
            true
        });
        changed
    }
}

/// The parent of a class: none, one resolved to its name, or one that did not
/// resolve and blocks every conversion.
enum Parent<'n> {
    None,
    Resolved(&'n str),
    Unresolved,
}

struct Privatizer<'r> {
    class_registry: &'r Registry,
    member_collector: &'r memberaccess::Collector,
}

impl Privatizer<'_> {
    /// Whether it narrowed a property.
    fn privatize_class<'a>(&self, arena: &'a Arena, class: &mut StmtClass<'a>) -> bool {
        if class.name.is_none() || !has_modifier(class.modifiers.as_deref(), "final") {
            return false;
        }
        let Some(class_fqn) = attributes_resolved_name(&class.attributes) else {
            return false;
        };
        if !self.class_registry.is_unique(class_fqn) {
            return false;
        }
        let mut changed = false;
        let parent = match &class.extends {
            None => Parent::None,
            Some(extends) => resolved_name(extends).map_or(Parent::Unresolved, Parent::Resolved),
        };
        for stmt in class.stmts.iter_mut().flatten() {
            if let Node::StmtClassMethod(method) = stmt
                && is_constructor(method)
            {
                changed |= self.privatize_promoted_parameters(arena, method, class_fqn, &parent);
                continue;
            }
            let Node::StmtPropertyList(property_list) = stmt else {
                continue;
            };
            if visibility(property_list.modifiers.as_deref()) != "protected" {
                continue;
            }
            let names: std::vec::Vec<&str> = property_list
                .props
                .iter()
                .flatten()
                .filter_map(|property| match property {
                    Node::StmtProperty(declared) => declared.var.as_ref().and_then(property_variable_name),
                    _ => None,
                })
                .collect();
            if !self.can_narrow(&names, class_fqn, &parent) {
                continue;
            }
            narrow(arena, property_list.modifiers.as_mut());
            changed = true;
        }
        changed
    }

    /// Narrows each protected constructor-promoted property under the same
    /// guards as a declared one. A promoted property with hooks is left alone.
    fn privatize_promoted_parameters<'a>(
        &self,
        arena: &'a Arena,
        constructor: &mut StmtClassMethod<'a>,
        class_fqn: &str,
        parent: &Parent<'_>,
    ) -> bool {
        let mut changed = false;
        for param in constructor.params.iter_mut().flatten() {
            let Node::Parameter(parameter) = param else {
                continue;
            };
            if parameter.hooks.is_some() || visibility(parameter.modifiers.as_deref()) != "protected" {
                continue;
            }
            let Some(property_name) = parameter.var.as_ref().and_then(property_variable_name) else {
                continue;
            };
            if !self.can_narrow(&[property_name], class_fqn, parent) {
                continue;
            }
            narrow(arena, parameter.modifiers.as_mut());
            changed = true;
        }
        changed
    }

    /// Whether every named property is safe to privatize: a property list's
    /// one shared modifier covers them all.
    fn can_narrow(&self, property_names: &[&str], class_fqn: &str, parent: &Parent<'_>) -> bool {
        if matches!(parent, Parent::Unresolved) {
            return false;
        }
        for property_name in property_names {
            let (touched, resolvable) = self
                .member_collector
                .trait_touches(class_fqn, Kind::Property, property_name);
            if touched || !resolvable {
                return false;
            }
            let Parent::Resolved(parent_fqn) = parent else {
                continue;
            };
            let (forced_visible, resolvable) = self.class_registry.inherits_visible_property(parent_fqn, property_name);
            if forced_visible {
                return false;
            }
            // the registry holds project classes only
            if !resolvable
                && self
                    .member_collector
                    .ancestor_declares(class_fqn, Kind::Property, property_name)
                    != (false, true)
            {
                return false;
            }
            let (touched, resolvable) =
                self.member_collector
                    .ancestor_touches(class_fqn, Kind::Property, property_name);
            if touched || !resolvable {
                return false;
            }
        }
        true
    }
}

/// Flips protected to private, dropping `final` and any set visibility.
fn narrow<'a>(arena: &'a Arena, mut modifiers: Option<&mut Vec<'a, Node<'a>>>) {
    privatize(arena, modifiers.as_deref_mut());
    remove_modifiers(arena, modifiers.as_deref_mut(), &|name| name == "final");
    remove_modifiers(arena, modifiers, &|name| name.ends_with("(set)"));
}

fn is_constructor(method: &StmtClassMethod<'_>) -> bool {
    identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("__construct"))
}

/// A property variable's name without its `$`.
fn property_variable_name<'a>(node: &Node<'a>) -> Option<&'a str> {
    let Node::ExprVariable(variable) = node else {
        return None;
    };
    let name = identifier_name(variable.name.as_ref())?;
    Some(name.strip_prefix('$').unwrap_or(name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&PrivatizeFinalClassProtectedProperties::new(), source, expected);
    }

    #[test]
    fn narrows_a_protected_property_of_a_final_class_to_private() {
        check(
            r"<?php
final class Handler
{
    protected $value;
}",
            r"<?php
final class Handler
{
    private $value;
}",
        );
    }

    #[test]
    fn keeps_the_leading_indentation_and_preserves_a_static_modifier() {
        check(
            r"<?php
final class Handler
{
    protected static $value;
}",
            r"<?php
final class Handler
{
    private static $value;
}",
        );
    }

    #[test]
    fn narrows_every_property_sharing_one_protected_declaration() {
        check(
            r"<?php
final class Handler
{
    protected $first, $second;
}",
            r"<?php
final class Handler
{
    private $first, $second;
}",
        );
    }

    #[test]
    fn leaves_a_non_final_class_untouched() {
        let source = r"<?php
class Handler
{
    protected $value;
}";
        check(source, source);
    }

    #[test]
    fn leaves_public_and_private_properties_untouched() {
        let source = r"<?php
final class Handler
{
    public $value;

    private $helper;
}";
        check(source, source);
    }

    #[test]
    fn keeps_a_protected_property_that_redeclares_a_protected_parent_property() {
        let source = r"<?php
class ParentHandler
{
    protected $value;
}

final class Handler extends ParentHandler
{
    protected $value;
}";
        check(source, source);
    }

    #[test]
    fn narrows_when_the_parent_declares_the_property_private_imposing_no_constraint() {
        check(
            r"<?php
class ParentHandler
{
    private $value;
}

final class Handler extends ParentHandler
{
    protected $value;
}",
            r"<?php
class ParentHandler
{
    private $value;
}

final class Handler extends ParentHandler
{
    private $value;
}",
        );
    }

    #[test]
    fn narrows_a_property_the_parent_does_not_declare_at_all() {
        check(
            r"<?php
class ParentHandler
{
    protected $other;
}

final class Handler extends ParentHandler
{
    protected $value;
}",
            r"<?php
class ParentHandler
{
    protected $other;
}

final class Handler extends ParentHandler
{
    private $value;
}",
        );
    }

    #[test]
    fn keeps_every_protected_property_when_the_parent_lives_outside_the_collected_files() {
        let source = r"<?php
final class Handler extends \Vendor\BaseHandler
{
    protected $value;
}";
        check(source, source);
    }

    #[test]
    fn keeps_a_protected_property_overriding_a_grandparent_through_a_silent_parent() {
        let source = r"<?php
class GrandParentHandler
{
    protected $value;
}

class ParentHandler extends GrandParentHandler
{
}

final class Handler extends ParentHandler
{
    protected $value;
}";
        check(source, source);
    }

    #[test]
    fn keeps_a_protected_list_when_one_of_its_properties_is_forced_visible_by_the_parent() {
        let source = r"<?php
class ParentHandler
{
    protected $second;
}

final class Handler extends ParentHandler
{
    protected $first, $second;
}";
        check(source, source);
    }

    #[test]
    fn drops_the_final_modifier_which_a_private_property_cannot_carry() {
        check(
            r"<?php
final class Handler
{
    protected final $value = true;

    final protected $other = true;
}",
            r"<?php
final class Handler
{
    private $value = true;

    private $other = true;
}",
        );
    }

    #[test]
    fn drops_the_set_visibility_which_a_private_property_no_longer_needs() {
        check(
            r"<?php
final class Handler
{
    protected protected(set) string $value = 'a';

    private(set) protected string $other = 'b';

    public function __construct(protected private(set) int $promoted)
    {
    }
}",
            r"<?php
final class Handler
{
    private string $value = 'a';

    private string $other = 'b';

    public function __construct(private int $promoted)
    {
    }
}",
        );
    }

    #[test]
    fn leaves_a_public_property_with_a_protected_set_visibility_untouched() {
        let source = r"<?php
final class Handler
{
    public protected(set) string $value = 'a';

    protected(set) string $other = 'b';
}";
        check(source, source);
    }

    #[test]
    fn narrows_a_protected_promoted_property_and_drops_its_final_modifier() {
        check(
            r"<?php
final class Handler
{
    public function __construct(protected readonly int $first, protected final $second, public $third)
    {
    }
}",
            r"<?php
final class Handler
{
    public function __construct(private readonly int $first, private $second, public $third)
    {
    }
}",
        );
    }

    #[test]
    fn keeps_a_promoted_property_protected_when_the_parent_declares_it_protected() {
        let source = r"<?php
class ParentHandler
{
    protected $value;
}

final class Handler extends ParentHandler
{
    public function __construct(protected $value)
    {
    }
}";
        check(source, source);
    }

    #[test]
    fn keeps_a_promoted_property_protected_when_the_parent_lives_outside_the_collected_files() {
        let source = r"<?php
final class Handler extends ExternalParent
{
    public function __construct(protected $value)
    {
    }
}";
        check(source, source);
    }

    #[test]
    fn keeps_a_promoted_property_with_hooks_protected() {
        let source = r"<?php
final class Handler
{
    public function __construct(protected $value { get => 1; })
    {
    }
}";
        check(source, source);
    }

    #[test]
    fn keeps_a_property_protected_when_the_parent_reads_it_without_declaring_it() {
        let source = r"<?php
abstract class ParentHandler
{
    public function __construct()
    {
        if (isset($this->options)) {
            $this->configure($this->options);
        }
    }
}

final class Handler extends ParentHandler
{
    protected $options = [];
}";
        check(source, source);
    }

    #[test]
    fn keeps_a_property_protected_when_the_parent_writes_it_on_a_child_object() {
        let source = r"<?php
trait Resets
{
    public function reset($key)
    {
        $key->exponent = null;
    }
}

abstract class KeyLoader
{
    use Resets;

    public static function load(string $modulus): static
    {
        $key = new static();
        $key->modulus = $modulus;

        return $key;
    }
}

final class Key extends KeyLoader
{
    protected $modulus;

    protected $exponent;
}";
        check(source, source);
    }

    #[test]
    fn narrows_a_property_only_the_class_and_its_trait_read_on_an_object() {
        check(
            r"<?php
trait Compares
{
    public function equals(self $other)
    {
        return $other->value === 1;
    }
}

final class Handler
{
    use Compares;

    protected $value;
}",
            r"<?php
trait Compares
{
    public function equals(self $other)
    {
        return $other->value === 1;
    }
}

final class Handler
{
    use Compares;

    private $value;
}",
        );
    }

    #[test]
    fn keeps_a_static_property_protected_when_the_parent_writes_it_through_the_class_name() {
        let source = r"<?php
abstract class ParentHandler
{
    public function run()
    {
        Handler::$limit = 10;
    }
}

final class Handler extends ParentHandler
{
    protected static $limit = 5;
}";
        check(source, source);
    }

    #[test]
    fn keeps_a_property_protected_when_a_used_trait_declares_it() {
        let source = r"<?php
trait ValueTrait
{
    protected $value;
}

final class Handler
{
    use ValueTrait;

    protected $value = 100;
}";
        check(source, source);
    }

    #[test]
    fn keeps_properties_protected_when_the_used_trait_is_declared_elsewhere() {
        let source = r"<?php
final class Handler
{
    use SomeExternalTrait;

    protected $value = 100;
}";
        check(source, source);
    }

    #[test]
    fn narrows_a_property_no_vendor_ancestor_touches() {
        let root = std::env::temp_dir().join(format!("rustor-privatize-vendor-{}", std::process::id()));
        let files = [
            (
                "vendor/composer/autoload_classmap.php",
                "<?php\n\nreturn array(\n    'Kit\\\\BaseTest' => $vendorDir . '/kit/BaseTest.php',\n    'Kit\\\\Boots' => $vendorDir . '/kit/Boots.php',\n);\n",
            ),
            ("vendor/composer/autoload_psr4.php", "<?php\n\nreturn array(\n);\n"),
            (
                "vendor/kit/BaseTest.php",
                r"<?php namespace Kit; abstract class BaseTest { protected $declared; public function __construct(protected $promoted) {} public function run($method) { $this->$method(); $this->touched = 1; } }",
            ),
            (
                "vendor/kit/Boots.php",
                r"<?php namespace Kit; trait Boots { public function boot() { $this->booted = 1; } }",
            ),
        ];
        for (path, content) in files {
            let file = root.join(path);
            std::fs::create_dir_all(file.parent().expect("parent")).expect("create dir");
            std::fs::write(file, content).expect("write");
        }
        let source = r"<?php
final class ItemTest extends \Kit\BaseTest
{
    use \Kit\Boots;

    protected $declared;
    protected $promoted;
    protected $touched;
    protected $booted;
    protected $item;
}";
        let mut registry = Registry::new();
        let mut member_collector = memberaccess::Collector::new();
        member_collector.autoload_vendor(&root);
        rustor_base::testing::with_root(source, |_, tree| {
            registry.collect(tree);
            member_collector.collect(tree);
        });
        assert_rule(
            &PrivatizeFinalClassProtectedProperties::with_registry(Arc::new(registry), Arc::new(member_collector)),
            source,
            &source.replace("protected $item;", "private $item;"),
        );
        std::fs::remove_dir_all(&root).expect("remove dir");
    }
}
