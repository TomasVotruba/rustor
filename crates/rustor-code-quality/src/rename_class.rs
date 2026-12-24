//! Renames configured classes wherever the code names them - new, static calls,
//! `::class`, instanceof, catch, type declarations, extends, implements, trait
//! uses, attributes - and in docblock types, writing the new name fully
//! qualified. An import of an old class nothing references any more is dropped.
//!
//! Only the scanned classes stand in for reflection: a rename they prove wrong
//! is skipped, and so is a constant fetch on a known class whose constant the
//! new class does not prove to declare.

mod docblock;
mod imports;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Node, StmtClass};
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolve_names, resolved_name};

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docclass::ClassHierarchy;
use rustor_base::rule::internal::nodeutil;
use rustor_base::rule::internal::nodewalk;

/// PHP's own concrete classes a rename commonly targets, lowercased.
const CORE_CLASSES: &[&str] = &[
    "stdclass",
    "datetime",
    "datetimeimmutable",
    "datetimezone",
    "dateinterval",
    "dateperiod",
    "closure",
    "generator",
    "arrayobject",
    "arrayiterator",
    "splobjectstorage",
    "exception",
    "error",
];

/// Renames classes per its configuration; unconfigured it changes nothing.
#[derive(Default)]
pub struct RenameClass {
    class_registry: Option<Arc<Registry>>,
    signatures: Option<Arc<Collector>>,
    /// Lowercased old class to its new name.
    new_by_old: HashMap<String, String>,
    /// Keeps the imports of renamed classes, as Rector does without name importing or unused import removal.
    keeps_imports: bool,
}

impl RenameClass {
    pub fn new() -> Self {
        Self::default()
    }

    /// Judges renames against the scanned classes.
    pub fn with_registry(class_registry: Arc<Registry>, signatures: Arc<Collector>) -> Self {
        RenameClass {
            class_registry: Some(class_registry),
            signatures: Some(signatures),
            new_by_old: HashMap::new(),
            keeps_imports: false,
        }
    }

    /// Keeps the imports of renamed classes when set.
    pub fn keeping_imports(mut self, keeps_imports: bool) -> Self {
        self.keeps_imports = keeps_imports;
        self
    }

    /// Reads the old-to-new class map.
    pub fn configure(&mut self, configuration: &str) -> Result<(), String> {
        // PHP dumps an empty array as a list
        if configuration.trim() == "[]" {
            self.new_by_old.clear();
            return Ok(());
        }
        let new_by_old_class: HashMap<String, String> = serde_json::from_str(configuration)
            .map_err(|error| format!("expected a map of old to new class names: {error}"))?;
        let mut new_by_old = HashMap::new();
        for (old_class, new_class) in &new_by_old_class {
            if old_class == new_class {
                return Err(format!(
                    "rename {old_class:?} class to a different one, as the old and new class name are the same"
                ));
            }
            let old_class = old_class.strip_prefix('\\').unwrap_or(old_class);
            let new_class = new_class.strip_prefix('\\').unwrap_or(new_class);
            if old_class.is_empty() || new_class.is_empty() {
                return Err("class names must not be empty".to_string());
            }
            new_by_old.insert(old_class.to_lowercase(), new_class.to_string());
        }
        self.new_by_old = new_by_old;
        Ok(())
    }

    /// The class a name is renamed to, none for a case-only rename the name already has.
    fn new_class(&self, class_name: &str) -> Option<&String> {
        self.new_by_old
            .get(&class_name.to_lowercase())
            .filter(|new_class| new_class.as_str() != class_name)
    }

    /// Mirrors Rector's guards against a rename that would not compile.
    fn is_valid_change<'a>(
        &self,
        node: &Node<'a>,
        parent: &Node<'a>,
        new_class: &str,
        final_classes: &HashSet<String>,
    ) -> bool {
        match parent {
            // a function or constant name, not a class
            Node::ExprFunctionCall(_) | Node::ExprConstFetch(_) => false,
            Node::ExprNew(_) | Node::ExprStaticCall(_) => !self.is_interface(new_class),
            Node::ExprClassConstFetch(fetch) => {
                let Some(const_name) = nodeutil::identifier_name(fetch.r#const.as_ref()) else {
                    return false;
                };
                const_name.eq_ignore_ascii_case("class")
                    || self.keeps_constant(resolved_name(node).unwrap_or_default(), new_class, const_name)
            }
            Node::StmtClass(owner) => {
                if owner
                    .extends
                    .as_ref()
                    .is_some_and(|extends| std::ptr::eq(extends, node))
                {
                    // a class must not end up extending itself, an interface or a final class
                    if attributes_resolved_name(&owner.attributes)
                        .unwrap_or_default()
                        .eq_ignore_ascii_case(new_class)
                    {
                        return false;
                    }
                    return !self.is_interface(new_class)
                        && !final_classes.contains(&new_class.to_lowercase())
                        && !self.is_final(new_class);
                }
                !self.is_known_class(new_class)
            }
            Node::StmtEnum(_) | Node::StmtInterface(_) => !self.is_known_class(new_class),
            _ => true,
        }
    }

    /// Whether a constant fetch survives the rename: on a class nothing declares
    /// it does, on a known class the new class must prove it declares it too.
    fn keeps_constant(&self, old_class: &str, new_class: &str, const_name: &str) -> bool {
        if !self.is_declared(old_class) {
            return true;
        }
        self.signatures
            .as_ref()
            .is_some_and(|signatures| signatures.declares_class_constant(new_class, const_name))
    }

    /// Whether the name is a scanned or vendor class or interface, or a core class.
    fn is_declared(&self, class_name: &str) -> bool {
        if is_core_class(class_name) {
            return true;
        }
        self.class_registry
            .as_ref()
            .is_some_and(|registry| registry.is_unique(class_name) || registry.is_interface(class_name))
            || self
                .signatures
                .as_ref()
                .is_some_and(|signatures| ClassHierarchy::is_unique(signatures.as_ref(), class_name))
    }

    fn is_final(&self, class_name: &str) -> bool {
        self.signatures
            .as_ref()
            .is_some_and(|signatures| signatures.is_final_class(class_name))
    }

    fn is_interface(&self, class_name: &str) -> bool {
        self.class_registry
            .as_ref()
            .is_some_and(|registry| registry.is_interface(class_name))
    }

    /// Whether the name is a scanned or core class, not an interface.
    fn is_known_class(&self, class_name: &str) -> bool {
        if is_core_class(class_name) {
            return true;
        }
        self.class_registry
            .as_ref()
            .is_some_and(|registry| registry.is_unique(class_name) && !registry.is_interface(class_name))
    }
}

impl Rule for RenameClass {
    fn name(&self) -> &'static str {
        "rename-class"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self.new_by_old.is_empty() {
            return false;
        }
        let arena = context.arena;
        let final_classes = collect_final_classes(root);
        let mut renamed_old: HashSet<String> = HashSet::new();
        let new_names: RefCell<HashMap<usize, String>> = RefCell::new(HashMap::new());

        nodewalk::replace_with_parent(
            root,
            &mut |node, parent| {
                if !is_name_node(node) {
                    return false;
                }
                let Some(resolved) = resolved_name(node) else {
                    return false;
                };
                let lowered = resolved.to_lowercase();
                let Some(new_class) = self.new_class(resolved) else {
                    return false;
                };
                if !self.is_valid_change(node, parent, new_class, &final_classes) {
                    return false;
                }
                renamed_old.insert(lowered);
                new_names
                    .borrow_mut()
                    .insert(node as *const Node<'a> as usize, new_class.clone());
                true
            },
            &mut |node| {
                let new_class = new_names.borrow_mut().remove(&(node as *const Node<'a> as usize))?;
                let trivia = nodewalk::leading_token(node).and_then(|token| token.free_floating);
                Some(nodeutil::fully_qualified_name(arena, &new_class, trivia))
            },
        );

        if !renamed_old.is_empty() {
            nodewalk::inspect_mut(root, &mut |node| {
                if let Node::StmtClass(class) = node {
                    remove_duplicate_implements(class);
                }
                true
            });
        }

        self.rename_docblocks(arena, root, &mut renamed_old);

        // every rename, of a name or in a docblock, records the old class
        if renamed_old.is_empty() {
            return false;
        }
        if !self.keeps_imports {
            imports::remove_renamed_imports(arena, root, &renamed_old);
        }
        // the rules after this one read the new names
        resolve_names(arena, root);
        true
    }
}

fn is_core_class(class_name: &str) -> bool {
    let lowered = class_name.strip_prefix('\\').unwrap_or(class_name).to_lowercase();
    CORE_CLASSES.contains(&lowered.as_str())
}

fn is_name_node(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_)
    )
}

/// The lowercased names of the final classes the file declares.
fn collect_final_classes(root: &Node<'_>) -> HashSet<String> {
    let mut final_classes = HashSet::new();
    nodewalk::inspect(root, &mut |node| {
        if let Node::StmtClass(class) = node {
            for modifier in class.modifiers.iter().flatten() {
                if nodeutil::identifier_name(Some(modifier)).is_some_and(|name| name.eq_ignore_ascii_case("final")) {
                    final_classes.insert(
                        attributes_resolved_name(&class.attributes)
                            .unwrap_or_default()
                            .to_lowercase(),
                    );
                }
            }
        }
        true
    });
    final_classes
}

/// Drops an interface a rename made the class implement twice, which PHP
/// rejects.
fn remove_duplicate_implements(class: &mut StmtClass<'_>) {
    let Some(implements) = class.implements.as_mut() else {
        return;
    };
    let mut seen = HashSet::new();
    let mut index = 0;
    while index < implements.len() {
        let interface_name = match resolved_name(&implements[index]) {
            Some(name) => name.to_string(),
            None if matches!(implements[index], Node::NameFullyQualified(_)) => nodeutil::name_text(&implements[index]),
            None => {
                index += 1;
                continue;
            }
        };
        if seen.insert(interface_name.to_lowercase()) {
            index += 1;
            continue;
        }
        implements.remove(index);
        if let Some(separators) = class.implements_separator_tkns.as_mut()
            && index - 1 < separators.len()
        {
            separators.remove(index - 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::RenameClass;
    use rustor_base::classresolver::Registry;
    use rustor_base::classsignature::Collector;
    use rustor_base::testing::{apply_and_print, with_root};

    const CONFIGURATION: &str = r#"{
	"Source\\OldClass": "Source\\NewClass",
	"Source\\OldClassWithTypo": "Source\\NewClassWithoutTypo",
	"Source\\FirstInterface": "Source\\ThirdInterface",
	"Source\\SecondInterface": "Source\\ThirdInterface",
	"Source\\SomeBasicDateTime": "Source\\SomeBasicDateTimeInterface",
	"Twig_Extension_Sandbox": "Twig\\Extension\\SandboxExtension",
	"Doctrine\\DBAL\\DBALException": "Doctrine\\DBAL\\Exception",
	"MyNamespace\\AbstractMigration": "MyNamespace\\BaseMigration",
	"MyNamespace\\MylegacyClass": "MyNewNamespace\\MyNewClass",
	"Countable": "stdClass",
	"Acme\\Foo\\DoNotUpdateExistingTargetNamespace": "Acme\\Bar\\DoNotUpdateExistingTargetNamespace"
}"#;

    fn apply(configuration: &str, source: &str, scanned: &str) -> String {
        let mut registry = Registry::new();
        let mut signatures = Collector::new();
        if !scanned.is_empty() {
            with_root(scanned, |_, root| {
                registry.collect(root);
                signatures.collect(root);
            });
        }
        let mut rule = RenameClass::with_registry(Arc::new(registry), Arc::new(signatures));
        if !configuration.is_empty() {
            rule.configure(configuration).expect("configure");
        }
        apply_and_print(&rule, source)
    }

    #[test]
    fn renames_every_code_position_and_drops_the_old_import() {
        assert_eq!(
            apply(
                CONFIGURATION,
                r#"<?php
namespace App;

use Source\OldClass;

#[OldClass]
final class Consumer extends OldClass implements OldClass
{
    use OldClass;

    private ?OldClass $property;

    public function run(OldClass|int $value): OldClass
    {
        if ($value instanceof OldClass) {
            return new OldClass();
        }
        try {
            OldClass::create();
        } catch (OldClass $exception) {
        }
        return OldClass::$instance ?? OldClass::class;
    }
}
"#,
                ""
            ),
            r#"<?php
namespace App;

#[\Source\NewClass]
final class Consumer extends \Source\NewClass implements \Source\NewClass
{
    use \Source\NewClass;

    private ?\Source\NewClass $property;

    public function run(\Source\NewClass|int $value): \Source\NewClass
    {
        if ($value instanceof \Source\NewClass) {
            return new \Source\NewClass();
        }
        try {
            \Source\NewClass::create();
        } catch (\Source\NewClass $exception) {
        }
        return \Source\NewClass::$instance ?? \Source\NewClass::class;
    }
}
"#
        );
    }

    #[test]
    fn keeps_the_old_import_when_set() {
        let mut rule = RenameClass::new().keeping_imports(true);
        rule.configure(r#"{"Source\\OldClass": "Source\\NewClass"}"#)
            .expect("configure");
        assert_eq!(
            apply_and_print(
                &rule,
                "<?php
namespace App;

use Source\\OldClass;

final class Consumer
{
    public function run(OldClass $value)
    {
    }
}
"
            ),
            "<?php
namespace App;

use Source\\OldClass;

final class Consumer
{
    public function run(\\Source\\NewClass $value)
    {
    }
}
"
        );
    }

    #[test]
    fn matches_a_name_case_insensitively() {
        assert_eq!(
            apply(
                CONFIGURATION,
                r#"<?php
namespace Fixture;

use Source\OldClassWithTypo;

class NameInsensitive extends OldClassWithTypO
{
    public function run(): OLDClassWithTYPO
    {
        return new OldClassWithTYPO;
    }
}
"#,
                ""
            ),
            r#"<?php
namespace Fixture;

class NameInsensitive extends \Source\NewClassWithoutTypo
{
    public function run(): \Source\NewClassWithoutTypo
    {
        return new \Source\NewClassWithoutTypo;
    }
}
"#
        );
    }

    #[test]
    fn skips_a_case_only_rename_the_name_already_has() {
        let source = r#"<?php
namespace Fixture;

use Doctrine\DBAL\Platforms\SQLitePlatform;

final class SkipCaseOnlyRenameAlreadyCorrect
{
    /**
     * @param SQLitePlatform $platform
     */
    public function run($platform): bool
    {
        return $platform instanceof SQLitePlatform;
    }
}
"#;
        let configuration =
            r#"{"Doctrine\\DBAL\\Platforms\\SqlitePlatform": "Doctrine\\DBAL\\Platforms\\SQLitePlatform"}"#;
        assert_eq!(apply(configuration, source, ""), source);
    }

    #[test]
    fn implements_the_shared_new_interface_once() {
        assert_eq!(
            apply(
                CONFIGURATION,
                r#"<?php
namespace Fixture;

use Source\FirstInterface;
use Source\SecondInterface;

final class DoNotImplementInterfaceTwice implements FirstInterface, SecondInterface
{
}
"#,
                ""
            ),
            r#"<?php
namespace Fixture;

final class DoNotImplementInterfaceTwice implements \Source\ThirdInterface
{
}
"#
        );
    }

    #[test]
    fn skips_extending_the_renamed_class_itself() {
        assert_eq!(
            apply(
                CONFIGURATION,
                r#"<?php
namespace MyNamespace;

abstract class AbstractMigration {}

abstract class BaseMigration extends AbstractMigration {}

class MyMigration extends AbstractMigration {}
"#,
                ""
            ),
            r#"<?php
namespace MyNamespace;

abstract class AbstractMigration {}

abstract class BaseMigration extends AbstractMigration {}

class MyMigration extends \MyNamespace\BaseMigration {}
"#
        );
    }

    #[test]
    fn renames_a_fully_qualified_class_string_of_an_annotation() {
        assert_eq!(
            apply(
                CONFIGURATION,
                r#"<?php
use Symfony\Component\Validator\Constraints as Assert;

final class CallbackWithCurlyBraces
{
    /**
     * @Assert\Choice(callback={"MyNamespace\MylegacyClass", "getChoices"}, message="MylegacyClass")
     */
    private $attribute;
}
"#,
                ""
            ),
            r#"<?php
use Symfony\Component\Validator\Constraints as Assert;

final class CallbackWithCurlyBraces
{
    /**
     * @Assert\Choice(callback={"MyNewNamespace\MyNewClass", "getChoices"}, message="MylegacyClass")
     */
    private $attribute;
}
"#
        );
    }

    #[test]
    fn keeps_a_namespace_import_still_in_use() {
        assert_eq!(
            apply(
                CONFIGURATION,
                r#"<?php
namespace Fixture;

use Source;

/** @var Source\OldClass $var */
$var = new Source\Other();
"#,
                ""
            ),
            r#"<?php
namespace Fixture;

use Source;

/** @var \Source\NewClass $var */
$var = new Source\Other();
"#
        );
    }

    #[test]
    fn renames_docblock_types_through_imports_and_aliases_and_drops_the_imports_left_unused() {
        assert_eq!(
            apply(
                CONFIGURATION,
                r#"<?php
namespace Fixture;

use Source\OldClass as OldSomeClass;
use Source;

/** @var OldSomeClass $var */
$var = get();

/** @var Source\OldClass $other */
$other = get();
"#,
                ""
            ),
            r#"<?php
namespace Fixture;

/** @var \Source\NewClass $var */
$var = get();

/** @var \Source\NewClass $other */
$other = get();
"#
        );
    }

    #[test]
    fn renames_property_throws_and_template_bound_tags() {
        assert_eq!(
            apply(
                CONFIGURATION,
                r#"<?php
namespace Fixture;

use Source\OldClass;
use Doctrine\DBAL\DBALException;
use MyNamespace\MylegacyClass;

/**
 * @property OldClass $some
 * @property-read array<int, OldClass> $someRead
 * @template T of MylegacyClass
 */
class RenamePropertyRead
{
    /**
     * @throws DBALException when it fails
     * @return T
     */
    public function run()
    {
    }
}
"#,
                ""
            ),
            r#"<?php
namespace Fixture;

/**
 * @property \Source\NewClass $some
 * @property-read array<int, \Source\NewClass> $someRead
 * @template T of \MyNewNamespace\MyNewClass
 */
class RenamePropertyRead
{
    /**
     * @throws \Doctrine\DBAL\Exception when it fails
     * @return T
     */
    public function run()
    {
    }
}
"#
        );
    }

    #[test]
    fn renames_a_fully_qualified_underscored_docblock_type() {
        assert_eq!(
            apply(
                CONFIGURATION,
                r#"<?php
namespace Fixture;

final class UnderscoreDoc
{
    /**
     * @var \Twig_Extension_Sandbox
     */
    public $sandboxExtension;
}
"#,
                ""
            ),
            r#"<?php
namespace Fixture;

final class UnderscoreDoc
{
    /**
     * @var \Twig\Extension\SandboxExtension
     */
    public $sandboxExtension;
}
"#
        );
    }

    #[test]
    fn renames_doctrine_relation_targets_and_jms_types() {
        assert_eq!(
            apply(
                CONFIGURATION,
                r#"<?php
namespace Fixture;

use Doctrine\ORM\Mapping as ORM;
use JMS\Serializer\Annotation as Serializer;

class Entity
{
    /**
     * @ORM\OneToMany(targetEntity="Source\OldClass")
     */
    public $entityProperty;

    /**
     * @Serializer\Type("array<Source\OldClass>")
     */
    public $flights = [];
}
"#,
                ""
            ),
            r#"<?php
namespace Fixture;

use Doctrine\ORM\Mapping as ORM;
use JMS\Serializer\Annotation as Serializer;

class Entity
{
    /**
     * @ORM\OneToMany(targetEntity="Source\NewClass")
     */
    public $entityProperty;

    /**
     * @Serializer\Type("array<Source\NewClass>")
     */
    public $flights = [];
}
"#
        );
    }

    #[test]
    fn keeps_a_same_named_docblock_class_in_another_namespace() {
        assert_eq!(
            apply(
                CONFIGURATION,
                r#"<?php
use \Company2\Bar;

final class SkipDocblockRenameDifferentNamespace
{
    /**
     * @param Bar $foo
     */
    public function run($foo)
    {
    }
}
"#,
                ""
            ),
            r#"<?php
use \Company2\Bar;

final class SkipDocblockRenameDifferentNamespace
{
    /**
     * @param Bar $foo
     */
    public function run($foo)
    {
    }
}
"#
        );
    }

    #[test]
    fn renames_a_constant_fetch_on_a_class_nothing_declares() {
        assert_eq!(
            apply(
                CONFIGURATION,
                r#"<?php
namespace Fixture;

use Source\OldClass;

echo OldClass::SOME_VALUE;
echo OldClass::class;
"#,
                ""
            ),
            r#"<?php
namespace Fixture;

echo \Source\NewClass::SOME_VALUE;
echo \Source\NewClass::class;
"#
        );
    }

    #[test]
    fn resolves_each_braced_namespace_on_its_own() {
        assert_eq!(
            apply(
                CONFIGURATION,
                r#"<?php
namespace Acme {
   use Acme\Foo\DoNotUpdateExistingTargetNamespace;

   DoNotUpdateExistingTargetNamespace::run();
}

namespace Acme\Foo {
    /**
     * @deprecated Use Acme\Bar\DoNotUpdateExistingTargetNamespace instead!
     */
    final class DoNotUpdateExistingTargetNamespace
    {
    }
}
"#,
                ""
            ),
            r#"<?php
namespace Acme {
   \Acme\Bar\DoNotUpdateExistingTargetNamespace::run();
}

namespace Acme\Foo {
    /**
     * @deprecated Use Acme\Bar\DoNotUpdateExistingTargetNamespace instead!
     */
    final class DoNotUpdateExistingTargetNamespace
    {
    }
}
"#
        );
    }

    #[test]
    fn drops_an_import_right_after_the_open_tag() {
        assert_eq!(
            apply(
                CONFIGURATION,
                "<?php\n\nuse Source\\OldClass;\n\nclass A extends OldClass {}\n",
                ""
            ),
            "<?php\n\nclass A extends \\Source\\NewClass {}\n"
        );
    }

    #[test]
    fn drops_an_import_on_the_open_tag_line() {
        assert_eq!(
            apply(CONFIGURATION, "<?php\nuse Source\\OldClass;\n\nnew OldClass;\n", ""),
            "<?php\nnew \\Source\\NewClass;\n"
        );
    }

    #[test]
    fn leaves_functions_and_constants_of_the_same_name_alone() {
        assert_eq!(
            apply(
                CONFIGURATION,
                r#"<?php
namespace Source;

OldClass();
echo OldClass;
"#,
                ""
            ),
            r#"<?php
namespace Source;

OldClass();
echo OldClass;
"#
        );
    }

    #[test]
    fn declines_a_constant_fetch_of_a_vendor_class_the_new_class_lacks() {
        let configuration = r#"{"Symfony\\Component\\Validator\\Constraint": "Nette\\ComponentModel\\IComponent"}"#;
        let source = r#"<?php
namespace Fixture;

use Symfony\Component\Validator\Constraint;

echo Constraint::DEFAULT_GROUP;
"#;
        assert_eq!(apply(configuration, source, ""), source);
    }

    #[test]
    fn declines_a_constant_fetch_the_new_class_lacks() {
        let scanned = r#"<?php
namespace Source;

class OldClass { const SOME_VALUE = 1; const OTHER_VALUE = 2; }
class NewClass { const OTHER_VALUE = 2; }
"#;
        let source = r#"<?php
namespace Fixture;

use Source\OldClass;

echo OldClass::SOME_VALUE;
echo OldClass::OTHER_VALUE;
"#;
        let expected = r#"<?php
namespace Fixture;

use Source\OldClass;

echo OldClass::SOME_VALUE;
echo \Source\NewClass::OTHER_VALUE;
"#;
        assert_eq!(apply(CONFIGURATION, source, scanned), expected);
    }

    #[test]
    fn skips_invalid_changes_known_from_scanned_classes() {
        let scanned = r#"<?php
namespace Source;

interface SomeBasicDateTimeInterface {}
"#;
        let source = r#"<?php
namespace Fixture;

use Source\SomeBasicDateTime;

class ClassToInterface extends SomeBasicDateTime
{
    public function run(SomeBasicDateTime $dateTime)
    {
        $dateTime = new SomeBasicDateTime;
        return SomeBasicDateTime::createFromFormat('Y-m-d', '2020-01-01');
    }
}
"#;
        let expected = r#"<?php
namespace Fixture;

use Source\SomeBasicDateTime;

class ClassToInterface extends SomeBasicDateTime
{
    public function run(\Source\SomeBasicDateTimeInterface $dateTime)
    {
        $dateTime = new SomeBasicDateTime;
        return SomeBasicDateTime::createFromFormat('Y-m-d', '2020-01-01');
    }
}
"#;
        assert_eq!(apply(CONFIGURATION, source, scanned), expected);
    }

    #[test]
    fn skips_implementing_a_scanned_class() {
        let scanned = "<?php\nclass stdClass {}\n";
        let source = r#"<?php
namespace Fixture;

class InterfaceToClass implements \Countable
{
    public function run(\Countable $countable): \Countable
    {
    }
}
"#;
        let expected = r#"<?php
namespace Fixture;

class InterfaceToClass implements \Countable
{
    public function run(\stdClass $countable): \stdClass
    {
    }
}
"#;
        assert_eq!(apply(CONFIGURATION, source, scanned), expected);
    }

    #[test]
    fn skips_implementing_a_core_class() {
        let source = r#"<?php
namespace Fixture;

class InterfaceToClass implements \Countable
{
}
"#;
        assert_eq!(apply(CONFIGURATION, source, ""), source);
    }

    #[test]
    fn skips_extending_a_final_class() {
        let source = r#"<?php
namespace Source;

final class NewClass {}

class Child extends OldClass {}
"#;
        assert_eq!(apply(CONFIGURATION, source, ""), source);
    }

    #[test]
    fn skips_extending_a_scanned_final_class() {
        let scanned = "<?php\nnamespace Source;\n\nfinal class NewClass {}\n";
        let source = "<?php\nnamespace Fixture;\n\nclass Child extends \\Source\\OldClass {}\n";
        assert_eq!(apply(CONFIGURATION, source, scanned), source);
    }

    #[test]
    fn changes_nothing_unconfigured() {
        let source = "<?php\nnew \\Source\\OldClass();\n";
        assert_eq!(apply("", source, ""), source);
    }

    #[test]
    fn configure_accepts_empty_array() {
        let source = "<?php\nnew \\Source\\OldClass();\n";
        assert_eq!(apply("[]", source, ""), source);
    }

    #[test]
    fn configure_rejects_same_name() {
        assert!(RenameClass::new().configure(r#"{"Foo": "Foo"}"#).is_err());
        assert!(RenameClass::new().configure(r#"["Foo"]"#).is_err());
    }
}
