//! Rector's `PerNodeTypeResolver` tests: the type of a class-like, a name, a `new`, a parameter, a property, a
//! property fetch and a variable.

use php_parser::ast::Node;

use crate::classsignature::Collector;
use crate::nodeutil::identifier_name;
use crate::scope::{Scope, class_like_name, walk};
use crate::testing::with_root;
use crate::types::{FileTypes, Types};

/// What ask answers for each node it picks in file, in source order, with the classes of file and project known.
fn answers<T>(
    file: &str,
    project: &[&str],
    mut ask: impl FnMut(&Types<'_>, &Collector, &Node<'_>, &Scope<'_, '_>) -> Option<T>,
) -> Vec<T> {
    let mut signatures = Collector::new();
    for source in project.iter().chain([&file]) {
        with_root(source, |_, root| signatures.collect(root));
    }
    with_root(file, |_, root| {
        let types = Types::new(FileTypes::of(root, Some(&signatures)), Some(&signatures));
        let mut found = Vec::new();
        walk(root, &mut |node, scope| {
            found.extend(ask(&types, &signatures, node, scope))
        });
        found
    })
}

/// The name of each class-like pick accepts, in source order.
fn class_like_names(file: &str, pick: fn(&Node<'_>) -> bool) -> Vec<String> {
    answers(file, &[], |_, _, node, _| pick(node).then(|| class_like_name(node)))
}

const CLASS_AND_INTERFACE: &str =
    r"Rector\Tests\NodeTypeResolver\PerNodeTypeResolver\ClassAndInterfaceTypeResolver\Source";

#[test]
fn class_type() {
    let cases = [
        (
            "final class ClassWithParentInterface implements SomeInterface {}",
            "ClassWithParentInterface",
        ),
        (
            "final class ClassWithParentClass extends ParentClass {}",
            "ClassWithParentClass",
        ),
        ("class ClassWithTrait { use AnotherTrait; }", "ClassWithTrait"),
        (
            "final class ClassWithParentTrait extends ClassWithTrait {}",
            "ClassWithParentTrait",
        ),
    ];
    for (class, expected) in cases {
        let file = format!("<?php\nnamespace {CLASS_AND_INTERFACE};\n{class}");
        let names = class_like_names(&file, |node| matches!(node, Node::StmtClass(_)));
        assert_eq!(names[0], format!("{CLASS_AND_INTERFACE}\\{expected}"), "{class}");
    }
}

#[test]
#[ignore = "an anonymous class is named class@anonymous, PHPStan names it AnonymousClass and a hash"]
fn anonymous_class_type() {
    let file = format!(
        "<?php\nnamespace {CLASS_AND_INTERFACE};\n\
         new class extends ParentClass implements SomeInterface {{ use AnotherTrait; }};"
    );
    let names = class_like_names(&file, |node| matches!(node, Node::StmtClass(_)));
    assert!(names[0].starts_with("AnonymousClass"), "{names:?}");
}

#[test]
fn interface_type() {
    let file = format!(
        "<?php\nnamespace {CLASS_AND_INTERFACE};\n\
         interface SomeInterfaceWithParentInterface extends SomeParentInterface {{}}"
    );
    let names = class_like_names(&file, |node| matches!(node, Node::StmtInterface(_)));
    assert_eq!(
        names[0],
        format!("{CLASS_AND_INTERFACE}\\SomeInterfaceWithParentInterface")
    );
}

/// PHPStan types a trait as the union of itself and the traits it uses.
#[test]
fn trait_type() {
    let namespace = r"Rector\Tests\NodeTypeResolver\PerNodeTypeResolver\TraitTypeResolver\Source";
    let another_trait = format!("<?php\nnamespace {namespace};\ntrait AnotherTrait {{}}");
    let file = format!("<?php\nnamespace {namespace};\ntrait TraitWithTrait {{ use AnotherTrait; }}");
    let found = answers(&file, &[&another_trait], |types, _, node, _| {
        let Node::StmtTrait(_) = node else {
            return None;
        };
        let name = class_like_name(node);
        let uses_another_trait = types.is_subtype(&name, &format!("{namespace}\\AnotherTrait"));
        Some((name, uses_another_trait))
    });
    assert_eq!(found, [(format!("{namespace}\\TraitWithTrait"), true)]);
}

#[test]
fn name_type() {
    let another_class = r"<?php
namespace Rector\Tests\NodeTypeResolver\Source;
class AnotherClass
{
    public function getParameters() {}
}";
    let file = r"<?php
namespace Rector\Tests\NodeTypeResolver\PerNodeTypeResolver\NameTypeResolver\Source;

use Rector\Tests\NodeTypeResolver\Source\AnotherClass;

final class ParentCall extends AnotherClass
{
    public function getParameters()
    {
        parent::getParameters();
    }
}";
    // the name of the parent class, which the scope walk skips, and `parent`
    let found = answers(file, &[another_class], |types, _, node, scope| match node {
        Node::StmtClass(class) => Some(types.class_types(class.extends.as_ref()?, scope)),
        Node::Name(_) => Some(types.class_types(node, scope)),
        _ => None,
    });
    let another_class = Some(vec![r"Rector\Tests\NodeTypeResolver\Source\AnotherClass".to_string()]);
    assert_eq!(found[found.len() - 2..], [another_class.clone(), another_class]);
}

const NEW_SOURCE: &str = r"Rector\Tests\NodeTypeResolver\PerNodeTypeResolver\NewTypeResolver\Source";

/// The classes of each `new` and whether it is a `SomeRealType`.
fn new_types(class: &str) -> Vec<(Option<Vec<String>>, bool)> {
    let some_real_type = format!("<?php\nnamespace {NEW_SOURCE};\nclass SomeRealType {{}}");
    let file = format!("<?php\nnamespace {NEW_SOURCE};\n{class}");
    answers(&file, &[&some_real_type], |types, _, node, scope| {
        let Node::ExprNew(_) = node else {
            return None;
        };
        let classes = types.object_types(node, scope);
        let target = format!("{NEW_SOURCE}\\SomeRealType");
        let is_some_real_type = classes.as_ref().is_some_and(|names| types.all_subtypes(names, &target));
        Some((classes, is_some_real_type))
    })
}

/// PHPStan types `new $class` as an object without a class.
#[test]
fn dynamic_new_type() {
    let found = new_types("final class NewDynamicNew { public function run($class) { new $class; } }");
    assert_eq!(found, [(None, false)]);
}

/// PHPStan types an anonymous class as an object without a class, with its parent types.
#[test]
fn anonymous_new_type() {
    let found =
        new_types("final class NewDynamicNewExtends { public function run() { new class extends SomeRealType {}; } }");
    let [(Some(classes), is_some_real_type)] = found.as_slice() else {
        panic!("{found:?}");
    };
    assert!(classes[0].starts_with("class@anonymous"), "{classes:?}");
    assert!(is_some_real_type);
}

#[test]
fn param_type() {
    let namespace = r"Rector\Tests\NodeTypeResolver\PerNodeTypeResolver\ParamTypeResolver\Source";
    let html = format!("<?php\nnamespace {namespace};\nfinal class Html {{}}");
    let cases = [
        (
            "final class MethodParamTypeHint { public function __construct(Html $html) {} }",
            Some(vec![format!("{namespace}\\Html")]),
        ),
        // the docblock is left out: PHPStan types the parameter as mixed
        (
            "final class MethodParamDocBlock { /** @param Html $html */ public function __construct($html) {} }",
            None,
        ),
    ];
    for (class, expected) in cases {
        let file = format!("<?php\nnamespace {namespace};\n{class}");
        let found = answers(&file, &[&html], |types, _, node, scope| {
            let Node::Parameter(parameter) = node else {
                return None;
            };
            Some(
                parameter
                    .r#type
                    .as_ref()
                    .and_then(|declared| types.type_names(declared, scope)),
            )
        });
        assert_eq!(found[0], expected, "{class}");
    }
}

const PROPERTY_SOURCE: &str = r"Rector\Tests\NodeTypeResolver\PerNodeTypeResolver\PropertyTypeResolver\Source";

/// The docblock type of each property of the class, `-` for none.
fn property_types(class: &str, project: &[&str]) -> Vec<String> {
    let file = format!("<?php\nnamespace {PROPERTY_SOURCE};\n{class}");
    answers(&file, project, |_, signatures, node, scope| {
        let Node::StmtProperty(property) = node else {
            return None;
        };
        let Some(Node::ExprVariable(variable)) = property.var.as_ref() else {
            return None;
        };
        let name = identifier_name(variable.name.as_ref())?.trim_start_matches('$');
        Some(
            signatures
                .property_doc_type(&scope.class_name, name)
                .unwrap_or("-")
                .to_string(),
        )
    })
}

#[test]
fn property_type() {
    let html = format!("<?php\nnamespace {PROPERTY_SOURCE};\nclass Html {{}}");
    let extends_html =
        format!("<?php\nnamespace {PROPERTY_SOURCE};\nfinal class ClassThatExtendsHtml extends Html {{}}");
    let some_child = format!("<?php\nnamespace {PROPERTY_SOURCE};\nfinal class SomeChild {{}}");
    let method_param_doc_block = r"final class MethodParamDocBlock
{
    /**
     * @var Html
     */
    public $htmlProperty;

    /**
     * @var ClassThatExtendsHtml
     */
    public $anotherHtmlProperty;
}";
    assert_eq!(
        property_types(method_param_doc_block, &[&html, &extends_html]),
        [
            format!("{PROPERTY_SOURCE}\\Html"),
            format!("{PROPERTY_SOURCE}\\ClassThatExtendsHtml")
        ]
    );
    let action_class = r"final class ActionClass
{
    /**
     * @var SomeChild|null
     */
    private $someChildValueObject;

    public function someFunction()
    {
        $this->someChildValueObject = new SomeChild('value');
        $someChildValueObject = new SomeChild();
    }
}";
    assert_eq!(
        property_types(action_class, &[&some_child]),
        [format!("{PROPERTY_SOURCE}\\SomeChild|null")]
    );
}

#[test]
#[ignore = "a `self::*` docblock type is not read: PHPStan expands it to the class constants"]
fn property_type_of_constant_wildcard() {
    let enum_class = r"final class Enum
{
    const MODE_ADD = 'add';
    const MODE_EDIT = 'edit';
    const MODE_CLONE = 'clone';

    /**
     * @var self::*
     */
    public $mode;
}";
    assert_eq!(property_types(enum_class, &[]), ["'add'|'edit'|'clone'"]);
}

const FETCH_SOURCE: &str = r"Rector\Tests\NodeTypeResolver\PerNodeTypeResolver\PropertyFetchTypeResolver\Source";

const FETCH_CLASSES: &str = r"final class Abc {}

final class ClassWithNativePropsPhp80
{
    public mixed $explicitMixed;
    public Abc|string $abcOrString;
}

final class ClassWithTypedPropertyTypes
{
    public $implicitMixed;
    public string $text;
    public int $number;
    public ?string $textNullable;
    public ?int $numberNullable;
    public Abc $abc;
    public ?Abc $abcNullable;
    public \Rector\Tests\NodeTypeResolver\PerNodeTypeResolver\PropertyFetchTypeResolver\Source\Abc $abcFQ;
    public IDontExist $nonexistent;
    public \A\B\C\IDontExist $nonexistentFQ;
    public array $array;
    /** @var array<Abc> */
    public array $arrayOfAbcs;
}

final class DocBlockProperties
{
    public $implicitMixed;
    /** @var mixed */
    public $explicitMixed;
    /** @var string */
    public $text;
    /** @var ?int */
    public $numberNullable;
    /** @var array<Abc> */
    public $arrayOfAbcs;
}";

/// The flow type of the first property fetch of `$props->{property}->xxx()` on the class, as PHPStan describes
/// it; `-` for one the pass does not prove, mixed and an error type included.
fn fetch_type(class: &str, property: &str) -> String {
    let source = format!("<?php\nnamespace {FETCH_SOURCE};\n{FETCH_CLASSES}");
    let file = format!(
        "<?php\nnamespace Rector\\Tests\\NodeTypeResolver\\PerNodeTypeResolver\\PropertyFetchTypeResolver\\Fixture;\n\
         use {FETCH_SOURCE}\\{class};\n\
         final class Fixture {{ public function run({class} $props): void {{ $props->{property}->xxx(); }} }}"
    );
    let found = answers(&file, &[&source], |types, _, node, _| {
        let Node::ExprPropertyFetch(_) = node else {
            return None;
        };
        Some(
            types
                .get(node)
                .map_or("-".to_string(), |known| known.members().join("|")),
        )
    });
    found[0].trim_start_matches('\\').replace("|\\", "|")
}

#[test]
fn property_fetch_type() {
    let abc = format!("{FETCH_SOURCE}\\Abc");
    let cases = [
        ("DocBlockProperties", "explicitMixed", "-".to_string()),
        ("DocBlockProperties", "implicitMixed", "-".to_string()),
        (
            "ClassWithTypedPropertyTypes",
            "thisDoesNotExistOnTheObject",
            "-".to_string(),
        ),
        ("ClassWithTypedPropertyTypes", "numberNullable", "int|null".to_string()),
        ("ClassWithTypedPropertyTypes", "abcNullable", format!("{abc}|null")),
        ("ClassWithTypedPropertyTypes", "textNullable", "string|null".to_string()),
        ("ClassWithTypedPropertyTypes", "array", "array".to_string()),
        ("ClassWithTypedPropertyTypes", "abcFQ", abc.clone()),
        ("ClassWithNativePropsPhp80", "explicitMixed", "-".to_string()),
        (
            "ClassWithTypedPropertyTypes",
            "nonexistent",
            format!("{FETCH_SOURCE}\\IDontExist"),
        ),
        ("ClassWithTypedPropertyTypes", "number", "int".to_string()),
        ("ClassWithTypedPropertyTypes", "abc", abc.clone()),
        ("ClassWithTypedPropertyTypes", "text", "string".to_string()),
        ("ClassWithNativePropsPhp80", "abcOrString", format!("{abc}|string")),
    ];
    for (class, property, expected) in cases {
        assert_eq!(fetch_type(class, property), expected, "{class}::${property}");
    }
}

#[test]
#[ignore = "the flow pass drops the item type of an array"]
fn property_fetch_type_of_typed_array_with_docblock() {
    let expected = format!("array<{FETCH_SOURCE}\\Abc>");
    assert_eq!(fetch_type("ClassWithTypedPropertyTypes", "arrayOfAbcs"), expected);
}

#[test]
#[ignore = "the flow pass reads no `@var` of a property, though `Collector::property_doc_type` has it"]
fn property_fetch_type_of_docblock() {
    let found = ["arrayOfAbcs", "numberNullable", "text"].map(|property| fetch_type("DocBlockProperties", property));
    let expected = [
        format!("array<{FETCH_SOURCE}\\Abc>"),
        "int|null".to_string(),
        "string".to_string(),
    ];
    assert_eq!(found, expected);
}

const VARIABLE_TYPES: &str = r"namespace Rector\Tests\NodeTypeResolver\PerNodeTypeResolver\VariableTypeResolver\Source;
final class AnotherType {}
final class FirstType {}
final class SecondType {}";

/// The name and the classes of each variable in the fixture, `-` for unknown ones. A declared property counts too,
/// so the positions in a class are one past Rector's.
fn variable_types(fixture: &str) -> Vec<(String, String)> {
    let source = format!("<?php\n{VARIABLE_TYPES}");
    answers(fixture, &[&source], |types, _, node, scope| {
        let Node::ExprVariable(variable) = node else {
            return None;
        };
        let classes = types
            .object_types(node, scope)
            .map_or("-".to_string(), |names| names.join("|"));
        Some((identifier_name(variable.name.as_ref())?.to_string(), classes))
    })
}

/// A read of the variable typed as `AnotherType`.
fn another_type(variable: &str) -> (String, String) {
    (variable.to_string(), ANOTHER_TYPE.to_string())
}

const ANOTHER_TYPE: &str = r"Rector\Tests\NodeTypeResolver\PerNodeTypeResolver\VariableTypeResolver\Source\AnotherType";

#[test]
fn variable_type_of_new_class() {
    let fixture = r"<?php
namespace Rector\Tests\NodeTypeResolver\PerNodeTypeResolver\VariableTypeResolver\Fixture;

use Rector\Tests\NodeTypeResolver\PerNodeTypeResolver\VariableTypeResolver\Source\AnotherType;
use Rector\Tests\NodeTypeResolver\PerNodeTypeResolver\VariableTypeResolver\Source\FirstType;
use Rector\Tests\NodeTypeResolver\PerNodeTypeResolver\VariableTypeResolver\Source\SecondType;

final class NewClass
{
    /**
     * @var FirstType
     */
    private $property;

    public function getValue(): SecondType
    {
        $variable = new AnotherType();
        $variable->test();
        $assignedVariable = $variable;
    }
}";
    let found = variable_types(fixture);
    assert_eq!(
        [&found[2], &found[4]],
        [&another_type("$variable"), &another_type("$variable")],
        "{found:?}"
    );
}

#[test]
fn variable_type_of_assignment() {
    let fixture = r"<?php
namespace Rector\Tests\NodeTypeResolver\PerNodeTypeResolver\VariableTypeResolver\Fixture;

use Rector\Tests\NodeTypeResolver\PerNodeTypeResolver\VariableTypeResolver\Source\AnotherType;
use Rector\Tests\NodeTypeResolver\PerNodeTypeResolver\VariableTypeResolver\Source\FirstType;
use Rector\Tests\NodeTypeResolver\PerNodeTypeResolver\VariableTypeResolver\Source\SecondType;

final class AssignmentClass
{
    /**
     * @var FirstType
     */
    private $property;

    public function getValue(): SecondType
    {
        $variable = new AnotherType();
        $assignedVariable = $variable;
    }
}

$someClass = new NewClass;";
    let found = variable_types(fixture);
    assert_eq!(found[3], another_type("$variable"), "{found:?}");
}

#[test]
fn variable_type_of_argument_typehint() {
    let fixture = r"<?php
namespace Rector\Tests\NodeTypeResolver\PerNodeTypeResolver\VariableTypeResolver\Fixture;

use Rector\Tests\NodeTypeResolver\PerNodeTypeResolver\VariableTypeResolver\Source\AnotherType;

array_map(function (AnotherType $useUse) {
    return $useUse;
}, [new AnotherType]);";
    let found = variable_types(fixture);
    assert_eq!(found[1], another_type("$useUse"), "{found:?}");
}
