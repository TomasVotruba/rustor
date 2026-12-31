//! Builds the configured rules of the project's rector.php - `withConfiguredRule()`, `ruleWithConfiguration()` and
//! `withComposerBasedRule()`.
//! The configuration is read by [`rectorphp`] and handed to each rule in the JSON of Rector's `dump-config`.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use rustor_base::rule::internal::configtype;
use serde_json::{Map, Value as Json, json};

use crate::rector::Rule;
use crate::rectorconfig::RectorConfig;
use crate::rectorphp::{ConfiguredCall, RectorPhp, Value};
use crate::rectorskip;
use crate::registry::ProjectData;
use crate::rule::core::*;
use crate::rule::downgrade::downgrade_attribute_to_annotation::DowngradeAttributeToAnnotation;
use crate::rule::phpunit::annotation_with_value_to_attribute::AnnotationWithValueToAttribute;

/// Every configurable Rector rule, its rustor rule and whether it does nothing without configuration.
const CONFIGURABLE_RULES: &[(&str, &str, bool)] = &[
    (
        r"Rector\Arguments\Rector\ClassMethod\ArgumentAdderRector",
        "argument-adder",
        true,
    ),
    (
        r"Rector\DowngradePhp80\Rector\Class_\DowngradeAttributeToAnnotationRector",
        "downgrade-attribute-to-annotation",
        false,
    ),
    (
        r"Rector\PHPUnit\AnnotationsToAttributes\Rector\Class_\AnnotationWithValueToAttributeRector",
        "annotation-with-value-to-attribute",
        true,
    ),
    (
        r"Rector\Php55\Rector\String_\StringClassNameToClassConstantRector",
        "class-string-to-class-constant",
        false,
    ),
    (
        r"Rector\Php80\Rector\Class_\AnnotationToAttributeRector",
        "annotation-to-attribute",
        true,
    ),
    (
        r"Rector\Php80\Rector\Class_\ClassPropertyAssignToConstructorPromotionRector",
        "constructor-property-promotion",
        false,
    ),
    (
        r"Rector\Php80\Rector\Property\NestedAnnotationToAttributeRector",
        "nested-annotation-to-attribute",
        true,
    ),
    (
        r"Rector\Php81\Rector\Class_\SpatieEnumClassToEnumRector",
        "spatie-enum-class-to-enum",
        false,
    ),
    (
        r"Rector\Removing\Rector\ClassMethod\ArgumentRemoverRector",
        "argument-remover",
        true,
    ),
    (
        r"Rector\Removing\Rector\Class_\RemoveInterfacesRector",
        "remove-interfaces",
        true,
    ),
    (
        r"Rector\Removing\Rector\FuncCall\RemoveFuncCallArgRector",
        "remove-func-call-arg",
        true,
    ),
    (
        r"Rector\Removing\Rector\FuncCall\RemoveFuncCallRector",
        "remove-func-call",
        true,
    ),
    (r"Rector\Renaming\Rector\Cast\RenameCastRector", "rename-cast", true),
    (
        r"Rector\Renaming\Rector\ClassConstFetch\RenameClassConstFetchRector",
        "rename-class-const-fetch",
        true,
    ),
    (
        r"Rector\Renaming\Rector\Class_\RenameAttributeRector",
        "rename-attribute",
        true,
    ),
    (
        r"Rector\Renaming\Rector\ConstFetch\RenameConstantRector",
        "rename-constant",
        true,
    ),
    (
        r"Rector\Renaming\Rector\FuncCall\RenameFunctionRector",
        "rename-function",
        true,
    ),
    (
        r"Rector\Renaming\Rector\MethodCall\RenameMethodRector",
        "rename-method",
        true,
    ),
    (RENAME_CLASS_RECTOR, "rename-class", true),
    (
        r"Rector\Renaming\Rector\PropertyFetch\RenamePropertyRector",
        "rename-property",
        true,
    ),
    (
        r"Rector\Transform\Rector\StaticCall\StaticCallToFuncCallRector",
        "static-call-to-func-call",
        true,
    ),
    (
        r"Rector\TypeDeclaration\Rector\ClassMethod\AddParamTypeDeclarationRector",
        "add-param-type-declaration",
        true,
    ),
    (
        r"Rector\TypeDeclaration\Rector\ClassMethod\AddReturnTypeDeclarationRector",
        "add-return-type-declaration",
        true,
    ),
    (
        r"Rector\TypeDeclaration\Rector\Property\TypedPropertyFromAssignsRector",
        "add-private-property-type",
        false,
    ),
    (
        r"Rector\Visibility\Rector\Class_\ChangeMethodVisibilityRector",
        "change-method-visibility",
        true,
    ),
];

const RENAME_CLASS_RECTOR: &str = r"Rector\Renaming\Rector\Name\RenameClassRector";
const ANNOTATION_TO_ATTRIBUTE_RECTOR: &str = r"Rector\Php80\Rector\Class_\AnnotationToAttributeRector";
const NESTED_ANNOTATION: &str = r"Rector\Php80\ValueObject\NestedAnnotationToAttribute";
const ANNOTATION_PROPERTY: &str = r"Rector\Php80\ValueObject\AnnotationPropertyToAttributeClass";
const DOWNGRADE_ATTRIBUTE: &str = r"Rector\DowngradePhp80\ValueObject\DowngradeAttributeToAnnotation";

/// The objects a configuration may hold, with their constructor parameters.
const OBJECTS: &[(&str, &[&str])] = &[
    (r"PHPStan\Type\ArrayType", &["keyType", "itemType"]),
    (r"PHPStan\Type\BooleanType", &[]),
    (r"PHPStan\Type\CallableType", &[]),
    (r"PHPStan\Type\Constant\ConstantBooleanType", &["value"]),
    (r"PHPStan\Type\FloatType", &[]),
    (r"PHPStan\Type\IntegerType", &[]),
    (r"PHPStan\Type\IterableType", &["keyType", "itemType"]),
    (r"PHPStan\Type\MixedType", &["isExplicitMixed"]),
    (r"PHPStan\Type\NeverType", &["isExplicit"]),
    (r"PHPStan\Type\NullType", &[]),
    (r"PHPStan\Type\ObjectType", &["className"]),
    (r"PHPStan\Type\ObjectWithoutClassType", &[]),
    (r"PHPStan\Type\StringType", &[]),
    (r"PHPStan\Type\UnionType", &["types"]),
    (r"PHPStan\Type\VoidType", &[]),
    (
        r"Rector\Arguments\ValueObject\ArgumentAdder",
        &[
            "class",
            "method",
            "position",
            "argumentName",
            "argumentDefaultValue",
            "argumentType",
            "scope",
        ],
    ),
    (
        r"Rector\Arguments\ValueObject\ArgumentAdderWithoutDefaultValue",
        &["class", "method", "position", "argumentName", "argumentType", "scope"],
    ),
    (DOWNGRADE_ATTRIBUTE, &["attributeClass", "tag"]),
    (
        r"Rector\PHPUnit\ValueObject\AnnotationWithValueToAttribute",
        &["annotationName", "attributeClass", "valueMap", "isOnClassLevel"],
    ),
    (
        ANNOTATION_PROPERTY,
        &["attributeClass", "annotationProperty", "doesNeedNewImport"],
    ),
    (
        r"Rector\Php80\ValueObject\AnnotationToAttribute",
        &[
            "tag",
            "attributeClass",
            "classReferenceFields",
            "useValueAsAttributeArgument",
        ],
    ),
    (
        NESTED_ANNOTATION,
        &["tag", "annotationPropertiesToAttributeClasses", "removeOriginal"],
    ),
    (
        r"Rector\Removing\ValueObject\ArgumentRemover",
        &["class", "method", "position", "value"],
    ),
    (
        r"Rector\Removing\ValueObject\RemoveFuncCallArg",
        &["function", "argumentPosition"],
    ),
    (
        r"Rector\Renaming\ValueObject\MethodCallRename",
        &["class", "oldMethod", "newMethod"],
    ),
    (
        r"Rector\Renaming\ValueObject\MethodCallRenameWithArrayKey",
        &["class", "oldMethod", "newMethod", "arrayKey"],
    ),
    (
        r"Rector\Renaming\ValueObject\RenameAttribute",
        &["oldAttribute", "newAttribute"],
    ),
    (
        r"Rector\Renaming\ValueObject\RenameCast",
        &["fromCastExprClass", "fromCastKind", "toCastKind"],
    ),
    (
        r"Rector\Renaming\ValueObject\RenameClassAndConstFetch",
        &["oldClass", "oldConstant", "newClass", "newConstant"],
    ),
    (
        r"Rector\Renaming\ValueObject\RenameClassConstFetch",
        &["oldClass", "oldConstant", "newConstant"],
    ),
    (
        r"Rector\Renaming\ValueObject\RenameProperty",
        &["type", "oldProperty", "newProperty"],
    ),
    (
        r"Rector\StaticTypeMapper\ValueObject\Type\SimpleStaticType",
        &["className"],
    ),
    (
        r"Rector\Transform\ValueObject\StaticCallToFuncCall",
        &["class", "method", "function"],
    ),
    (
        r"Rector\TypeDeclaration\ValueObject\AddParamTypeDeclaration",
        &["className", "methodName", "position", "paramType"],
    ),
    (
        r"Rector\TypeDeclaration\ValueObject\AddReturnTypeDeclaration",
        &["class", "method", "returnType"],
    ),
    (
        r"Rector\Visibility\ValueObject\ChangeMethodVisibility",
        &["class", "method", "visibility"],
    ),
];

/// A configured rule that cannot run as configured.
pub struct Unrunnable {
    /// The rustor rule, None when it is unknown.
    pub rule: Option<&'static str>,
    /// Why, for the user.
    pub reason: String,
}

/// The configured rules of the rector.php in the order Rector registers them, ready to run.
pub fn configured_rules(config: &RectorConfig, data: &ProjectData) -> Vec<Result<Box<dyn Rule>, Unrunnable>> {
    let configurations = read(&config.file, &config.configured, &config.skips.attributes);
    // Rector drops the imports of renamed classes only when it imports names or removes unused imports
    let keeps_imports = config.import_names != Some(true) && !config.remove_unused_imports;
    configurations
        .iter()
        .map(|configuration| {
            configuration
                .build(renamed_classes(&configurations), keeps_imports, data)
                .map_err(|reason| Unrunnable {
                    rule: CONFIGURABLE_RULES
                        .iter()
                        .find(|(class, ..)| *class == configuration.class)
                        .map(|(_, rule, _)| *rule),
                    reason,
                })
        })
        .collect()
}

/// The rules the sets configure and the configurable ones among rule_names, these also with their configuration from
/// the rector.php. What it does not read goes to warnings.
pub(crate) fn named_rules(
    set_calls: Vec<ConfiguredCall>,
    rector_php: Option<&RectorPhp>,
    rule_names: &[String],
    data: &ProjectData,
    warnings: &mut Vec<String>,
) -> Result<Vec<Box<dyn Rule>>, String> {
    let known_rules: Vec<&'static str> = CONFIGURABLE_RULES.iter().map(|(_, rule, _)| *rule).collect();
    let mut named: Vec<&(&str, &str, bool)> = Vec::new();
    for rule_name in rule_names {
        let rules = rectorskip::rector_rule_names(rule_name, &known_rules);
        for rule in CONFIGURABLE_RULES.iter().filter(|(_, rule, _)| rules.contains(rule)) {
            if !named.contains(&rule) {
                named.push(rule);
            }
        }
    }
    let mut calls = set_calls;
    let set_rules = CONFIGURABLE_RULES
        .iter()
        .filter(|(class, ..)| calls.iter().any(|call| call.class.as_deref() == Some(class)));
    let mut selected = named.clone();
    selected.extend(set_rules.filter(|rule| !named.contains(rule)));
    if selected.is_empty() {
        return Ok(Vec::new());
    }

    let no_file = Path::new("");
    let (file, skipped_attributes) = match rector_php {
        Some(rector_php) => (rector_php.file.as_path(), &rector_php.skips.attributes[..]),
        None => (no_file, &[][..]),
    };
    // the rector.php configures only the named rules
    let rector_php = rector_php.filter(|_| !named.is_empty());
    match rector_php {
        Some(rector_php) if rector_php.has_errors => {
            return Err(format!("{}: parse error", rector_php.file.display()));
        }
        Some(rector_php) => {
            warnings.extend(rector_php.loading_warning());
            calls.extend(
                rector_php
                    .configured
                    .iter()
                    .filter(|call| {
                        // a rule of unknown class may be any of the named ones
                        call.class
                            .as_deref()
                            .is_none_or(|class| named.iter().any(|(known, ..)| *known == class))
                    })
                    .cloned(),
            );
        }
        None => {}
    }
    let configurations = read(file, &calls, skipped_attributes);
    if let Some(unknown) = configurations
        .iter()
        .find(|configuration| configuration.class.is_empty())
        && let Err(error) = &unknown.entries
    {
        return Err(error.clone());
    }

    let mut rules = Vec::new();
    for (class, _, needs_configuration) in selected {
        match configurations
            .iter()
            .find(|configuration| configuration.class == *class)
        {
            Some(configuration) => rules.push(configuration.build(renamed_classes(&configurations), false, data)?),
            None if *needs_configuration => {
                let short_name = rectorskip::short_name(class);
                return Err(format!(
                    "{short_name} does nothing without configuration, add ->withConfiguredRule({short_name}::class, [...]) \
                     to rector.php in the project root"
                ));
            }
            None => {}
        }
    }
    Ok(rules)
}

/// The items of a configuration array, None for a number key.
type Entries = Vec<(Option<String>, Json)>;

/// One Rector class with the configuration of all its calls, or why it cannot run.
struct Configuration {
    /// Empty when it is not static.
    class: String,
    entries: Result<Entries, String>,
}

/// The configurations of the calls of the rector.php file. The configurations of one rule are merged as by
/// `array_merge()` in `RectorConfig::ruleWithConfiguration()`. AnnotationToAttributeRector leaves out the skipped
/// attribute and annotation classes.
fn read(file: &Path, calls: &[ConfiguredCall], skipped_attributes: &[String]) -> Vec<Configuration> {
    let mut configurations: Vec<Configuration> = Vec::new();
    for call in calls {
        let class = call.class.clone().unwrap_or_default();
        let entries = call
            .configuration
            .clone()
            .map_err(str::to_string)
            .and_then(|configuration| entries(&configuration))
            .map_err(|reason| {
                let rule = if class.is_empty() { "a configured rule" } else { &class };
                format!(
                    "{}:{}: cannot read the configuration of {rule}: {reason}",
                    file.display(),
                    call.line
                )
            });
        let Some(known) = configurations.iter_mut().find(|known| known.class == class) else {
            let entries = entries.and_then(|entries| {
                if class.is_empty() {
                    return Err(format!(
                        "{}:{}: the class of a configured rule is not static",
                        file.display(),
                        call.line
                    ));
                }
                Ok(entries)
            });
            configurations.push(Configuration { class, entries });
            continue;
        };
        match (&mut known.entries, entries) {
            (Ok(merged), Ok(entries)) => {
                for (key, value) in entries {
                    match merged.iter_mut().find(|(known, _)| key.is_some() && *known == key) {
                        Some(entry) => entry.1 = value,
                        None => merged.push((key, value)),
                    }
                }
            }
            (Ok(_), Err(error)) => known.entries = Err(error),
            (Err(_), _) => {}
        }
    }
    if let Some(configuration) = configurations
        .iter_mut()
        .find(|configuration| configuration.class == ANNOTATION_TO_ATTRIBUTE_RECTOR)
        && let Ok(entries) = &mut configuration.entries
    {
        entries.retain(|(_, entry)| {
            !["attributeClass", "tag"].iter().any(|property| {
                entry.get(*property).and_then(Json::as_str).is_some_and(|class| {
                    let class = class.trim_start_matches('\\');
                    skipped_attributes.iter().any(|skipped| skipped == class)
                })
            })
        });
    }
    configurations
}

/// The old to new classes of RenameClassRector, which RenameMethodRector also matches by.
fn renamed_classes(configurations: &[Configuration]) -> HashMap<String, String> {
    configurations
        .iter()
        .filter(|configuration| configuration.class == RENAME_CLASS_RECTOR)
        .flat_map(|configuration| configuration.entries.iter().flatten())
        .filter_map(|(old_class, new_class)| Some((old_class.clone()?, new_class.as_str()?.to_string())))
        .collect()
}

impl Configuration {
    fn build(
        &self,
        renamed_classes: HashMap<String, String>,
        keeps_imports: bool,
        data: &ProjectData,
    ) -> Result<Box<dyn Rule>, String> {
        let entries = self.entries.as_ref().map_err(Clone::clone)?;
        let Some((_, rule, _)) = CONFIGURABLE_RULES.iter().find(|(class, ..)| *class == self.class) else {
            return Err(format!(
                "rector.php configures {}, which rustor has no port of",
                self.class
            ));
        };
        build_rule(rule, entries, renamed_classes, keeps_imports, data)
            .map_err(|reason| format!("invalid configuration of {} in rector.php: {reason}", self.class))
    }
}

fn build_rule(
    rule: &str,
    entries: &Entries,
    renamed_classes: HashMap<String, String>,
    keeps_imports: bool,
    data: &ProjectData,
) -> Result<Box<dyn Rule>, String> {
    let php_version = data.php_version;
    let registry = || data.registry();
    let signatures = || data.signatures();
    let configuration = to_json(rule, entries)?.to_string();

    macro_rules! configured {
        ($rule:expr) => {{
            let mut rule = $rule;
            rule.configure(&configuration)?;
            Ok(Box::new(rule))
        }};
    }
    match rule {
        "add-param-type-declaration" => configured!(
            add_param_type_declaration::AddParamTypeDeclaration::with_registry(php_version, Some(registry()))
        ),
        "add-private-property-type" => configured!(add_private_property_type::AddPrivatePropertyType::with_collector(
            php_version,
            Some(registry()),
            signatures(),
        )),
        "add-return-type-declaration" => configured!(
            add_return_type_declaration::AddReturnTypeDeclaration::with_registry(php_version, Some(registry()))
        ),
        "annotation-to-attribute" => configured!(annotation_to_attribute::AnnotationToAttribute::with_registry(
            php_version,
            Some(registry()),
            Some(signatures()),
        )),
        "annotation-with-value-to-attribute" => {
            configured!(AnnotationWithValueToAttribute::new(php_version).with_class_registry(registry()))
        }
        "argument-adder" => configured!(argument_adder::ArgumentAdder::with_collector(
            php_version,
            Some(registry()),
            Some(signatures()),
        )),
        "argument-remover" => configured!(argument_remover::ArgumentRemover::with_registry(Some(registry()))),
        "change-method-visibility" => configured!(change_method_visibility::ChangeMethodVisibility::new()),
        "class-string-to-class-constant" => configured!(
            class_string_to_class_constant::ClassStringToClassConstant::with_registry_and_enums(
                php_version,
                registry(),
                data.enums() as Arc<dyn class_string_to_class_constant::EnumLookup>,
            )
        ),
        "constructor-property-promotion" => {
            configured!(constructor_property_promotion::ConstructorPropertyPromotion::new(
                php_version
            ))
        }
        "downgrade-attribute-to-annotation" => configured!(DowngradeAttributeToAnnotation::new()),
        "nested-annotation-to-attribute" => {
            configured!(nested_annotation_to_attribute::NestedAnnotationToAttribute::new(
                php_version
            ))
        }
        "remove-func-call" => configured!(remove_func_call::RemoveFuncCall::new()),
        "remove-func-call-arg" => configured!(remove_func_call_arg::RemoveFuncCallArg::new()),
        "remove-interfaces" => configured!(remove_interfaces::RemoveInterfaces::new()),
        "rename-attribute" => configured!(rename_attribute::RenameAttribute::new(php_version)),
        "rename-cast" => configured!(rename_cast::RenameCast::new()),
        "rename-class" => configured!(
            rename_class::RenameClass::with_registry(registry(), signatures()).keeping_imports(keeps_imports)
        ),
        "rename-class-const-fetch" => {
            configured!(rename_class_const_fetch::RenameClassConstFetch::with_registry(
                registry()
            ))
        }
        "rename-constant" => configured!(rename_constant::RenameConstant::new()),
        "rename-function" => configured!(rename_function::RenameFunction::new()),
        "rename-method" => {
            let mut rule = rename_method::RenameMethod::with_enums(registry(), data.enums());
            rule.set_renamed_classes(&renamed_classes);
            configured!(rule)
        }
        "rename-property" => configured!(rename_property::RenameProperty::with_registry(registry())),
        "spatie-enum-class-to-enum" => configured!(spatie_enum_class_to_enum::SpatieEnumClassToEnum::with_registry(
            php_version,
            registry(),
        )),
        "static-call-to-func-call" => {
            configured!(static_call_to_func_call::StaticCallToFuncCall::with_registry(registry()))
        }
        _ => Err(format!("{rule} takes no configuration")),
    }
}

/// The configuration as the rule reads it, refusing values the rule would pass over.
fn to_json(rule: &str, entries: &Entries) -> Result<Json, String> {
    let mut configuration = if entries.iter().all(|(key, _)| key.is_none()) {
        Json::Array(entries.iter().map(|(_, value)| value.clone()).collect())
    } else {
        let mut map = Map::new();
        for (key, value) in entries {
            let key = key.clone().ok_or("it mixes values with and without a string key")?;
            map.insert(key, value.clone());
        }
        Json::Object(map)
    };
    match rule {
        "add-private-property-type" | "constructor-property-promotion" | "spatie-enum-class-to-enum" => {
            if let Some((_, value)) = entries.iter().find(|(_, value)| !value.is_boolean()) {
                return Err(format!("expected true or false, got {value}"));
            }
            // the older form without a key
            if rule == "add-private-property-type"
                && let Some(inline_public) = configuration.get(0).cloned()
            {
                configuration = json!({"inline_public": inline_public});
            }
        }
        "add-param-type-declaration" | "add-return-type-declaration" => {
            for (_, declaration) in entries {
                let declared = declaration.get("paramType").or_else(|| declaration.get("returnType"));
                if declared
                    .and_then(configtype::parse)
                    .is_none_or(|declared| declared.members.is_empty())
                {
                    return Err(format!("unsupported type in {declaration}"));
                }
            }
        }
        _ => {}
    }
    Ok(configuration)
}

fn entries(configuration: &Value) -> Result<Entries, String> {
    let Value::Array(items) = configuration else {
        return Err("only an array of literals, constants and value objects can be read".to_string());
    };
    items
        .iter()
        .map(|(key, value)| Ok((key.as_ref().map(array_key).transpose()?.flatten(), json_value(value)?)))
        .collect()
}

/// The string key, None for a number one.
fn array_key(key: &Value) -> Result<Option<String>, String> {
    match json_value(key)? {
        Json::String(key) if key.parse::<i64>().is_ok_and(|number| number.to_string() == key) => Ok(None),
        Json::String(key) => Ok(Some(key)),
        Json::Number(number) if number.is_i64() => Ok(None),
        key => Err(format!("unsupported array key {key}")),
    }
}

/// The value in the JSON Rector's `dump-config` prints.
fn json_value(value: &Value) -> Result<Json, String> {
    match value {
        Value::String(string) => Ok(Json::String(string.clone())),
        Value::Scalar(scalar) => Ok(scalar.clone()),
        Value::Constant(class, name) => {
            constant(class, name).ok_or_else(|| format!("unknown constant {class}::{name}"))
        }
        Value::Object(class, arguments) => object(class, arguments),
        Value::Array(items) => {
            let mut map = Map::new();
            let mut next_index = 0;
            let mut is_list = true;
            for (key, item) in items {
                let key = match key.as_ref().map(json_value).transpose()? {
                    None => next_index.to_string(),
                    Some(Json::String(key)) => key,
                    Some(Json::Number(number)) if number.is_i64() => number.to_string(),
                    Some(key) => return Err(format!("unsupported array key {key}")),
                };
                is_list &= key == map.len().to_string();
                if let Ok(index) = key.parse::<i64>() {
                    next_index = next_index.max(index.saturating_add(1));
                }
                map.insert(key, json_value(item)?);
            }
            Ok(if is_list {
                Json::Array(map.into_iter().map(|(_, item)| item).collect())
            } else {
                Json::Object(map)
            })
        }
        Value::Other => {
            Err("only literals, constants, value objects and variables holding them can be read".to_string())
        }
    }
}

/// The constants Rector's rules are configured with.
fn constant(class: &str, name: &str) -> Option<Json> {
    Some(match (class, name) {
        (r"Rector\ValueObject\Visibility", "PUBLIC") => json!(1),
        (r"Rector\ValueObject\Visibility", "PROTECTED") => json!(2),
        (r"Rector\ValueObject\Visibility", "PRIVATE") => json!(4),
        (r"Rector\ValueObject\Visibility", "STATIC") => json!(8),
        (r"Rector\ValueObject\Visibility", "ABSTRACT") => json!(16),
        (r"Rector\ValueObject\Visibility", "FINAL") => json!(32),
        (r"Rector\Arguments\NodeAnalyzer\ArgumentAddingScope", "SCOPE_PARENT_CALL") => json!("parent_call"),
        (r"Rector\Arguments\NodeAnalyzer\ArgumentAddingScope", "SCOPE_METHOD_CALL") => json!("method_call"),
        (r"Rector\Arguments\NodeAnalyzer\ArgumentAddingScope", "SCOPE_CLASS_METHOD") => json!("class_method"),
        (r"Rector\ValueObject\MethodName", "CONSTRUCT") => json!("__construct"),
        (r"PhpParser\Node\Expr\Cast\Bool_", "KIND_BOOL")
        | (r"PhpParser\Node\Expr\Cast\Double", "KIND_DOUBLE")
        | (r"PhpParser\Node\Expr\Cast\Int_", "KIND_INT")
        | (r"PhpParser\Node\Expr\Cast\String_", "KIND_STRING") => json!(1),
        (r"PhpParser\Node\Expr\Cast\Bool_", "KIND_BOOLEAN")
        | (r"PhpParser\Node\Expr\Cast\Double", "KIND_FLOAT")
        | (r"PhpParser\Node\Expr\Cast\Int_", "KIND_INTEGER")
        | (r"PhpParser\Node\Expr\Cast\String_", "KIND_BINARY") => json!(2),
        (r"PhpParser\Node\Expr\Cast\Double", "KIND_REAL") => json!(3),
        (
            r"Rector\Php80\Rector\Class_\ClassPropertyAssignToConstructorPromotionRector"
            | r"Rector\TypeDeclaration\Rector\Property\TypedPropertyFromAssignsRector",
            "INLINE_PUBLIC",
        ) => json!("inline_public"),
        (r"Rector\Php80\Rector\Class_\ClassPropertyAssignToConstructorPromotionRector", "RENAME_PROPERTY") => {
            json!("rename_property")
        }
        (
            r"Rector\Php80\Rector\Class_\ClassPropertyAssignToConstructorPromotionRector",
            "ALLOW_MODEL_BASED_CLASSES",
        ) => json!("allow_model_based_classes"),
        (r"Rector\Php81\Rector\Class_\SpatieEnumClassToEnumRector", "TO_UPPER_SNAKE_CASE") => {
            json!("toUpperSnakeCase")
        }
        _ => return None,
    })
}

/// The object as a map of its properties and "@class".
fn object(class: &str, arguments: &[(Option<String>, Value)]) -> Result<Json, String> {
    let Some((_, parameters)) = OBJECTS.iter().find(|(known, _)| *known == class) else {
        return Err(format!("unsupported object new {class}()"));
    };
    let mut properties = Map::new();
    properties.insert("@class".to_string(), json!(class));
    for (position, (name, value)) in arguments.iter().enumerate() {
        let parameter = match name {
            Some(name) => parameters.iter().find(|parameter| *parameter == name),
            None => parameters.get(position),
        };
        let parameter = parameter.ok_or_else(|| format!("unsupported argument {} of new {class}()", position + 1))?;
        properties.insert(parameter.to_string(), json_value(value)?);
    }
    // Rector takes the attribute class for a missing tag
    if class == DOWNGRADE_ATTRIBUTE && properties.get("tag").is_none_or(Json::is_null) {
        let attribute_class = properties.get("attributeClass").cloned().unwrap_or_default();
        properties.insert("tag".to_string(), attribute_class);
    }
    // `'property' => 'Attribute'` is short for an AnnotationPropertyToAttributeClass
    if class == NESTED_ANNOTATION
        && let Some(nested) = properties.get_mut("annotationPropertiesToAttributeClasses")
    {
        let expand = |property: Json, attribute: Json| match attribute {
            Json::String(_) => {
                json!({"@class": ANNOTATION_PROPERTY, "attributeClass": attribute, "annotationProperty": property})
            }
            attribute => attribute,
        };
        *nested = match nested.take() {
            Json::Object(map) => map
                .into_iter()
                .map(|(property, attribute)| expand(Json::String(property), attribute))
                .collect(),
            Json::Array(items) => items
                .into_iter()
                .enumerate()
                .map(|(index, attribute)| expand(json!(index), attribute))
                .collect(),
            other => other,
        };
    }
    Ok(Json::Object(properties))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::mem::DropGuard;
    use std::path::PathBuf;

    use super::*;
    use crate::rectorphp;
    use crate::registry::ProjectCollector;
    use crate::testing::assert_rule;

    /// A project root holding the rector.php, removed on drop.
    struct Project(DropGuard<PathBuf, fn(PathBuf)>);

    impl Project {
        fn new(name: &str, config: &str) -> Self {
            let root = std::env::temp_dir().join(format!("rustor-configured-{name}-{}", std::process::id()));
            let root: DropGuard<PathBuf, fn(PathBuf)> = DropGuard::new(root, |root| {
                let _ = fs::remove_dir_all(root);
            });
            fs::create_dir_all(&*root).expect("temporary directory");
            fs::write(root.join("rector.php"), config).expect("rector.php");
            Project(root)
        }

        /// `RectorConfig::configure()` with the calls appended.
        fn configured(name: &str, calls: &str) -> Self {
            Self::new(name, &format!("<?php return RectorConfig::configure(){calls};"))
        }

        fn rector_php(&self) -> RectorPhp {
            rectorphp::read(&self.0.join("rector.php")).expect("rector.php")
        }

        /// The rules of a run of the rector.php.
        fn configured_rules(&self) -> Vec<Result<Box<dyn Rule>, Unrunnable>> {
            let rector_php = self.rector_php();
            let config = RectorConfig {
                file: rector_php.file,
                configured: rector_php.configured,
                ..RectorConfig::default()
            };
            configured_rules(&config, &ProjectCollector::default().finish())
        }

        fn entries(&self) -> Vec<(String, Result<Json, String>)> {
            let rector_php = self.rector_php();
            read(&rector_php.file, &rector_php.configured, &rector_php.skips.attributes)
                .into_iter()
                .map(|configuration| {
                    let json = configuration.entries.and_then(|entries| to_json("", &entries));
                    (configuration.class, json)
                })
                .collect()
        }

        fn named(&self, rule: &str) -> Result<Vec<Box<dyn Rule>>, String> {
            named_rules(
                Vec::new(),
                Some(&self.rector_php()),
                &[rule.to_string()],
                &ProjectCollector::default().finish(),
                &mut Vec::new(),
            )
        }
    }

    fn error(result: Result<Vec<Box<dyn Rule>>, String>) -> String {
        result.err().expect("an error")
    }

    #[test]
    fn reads_value_objects_constants_and_named_arguments() {
        let project = Project::new(
            "objects",
            r"<?php
use PHPStan\Type\{NullType, ObjectType, UnionType};
use Rector\Arguments\ValueObject\ArgumentAdder;
use Rector\Config\RectorConfig;
use Rector\ValueObject\Visibility;
use Rector\Visibility\ValueObject\ChangeMethodVisibility;

return static function (RectorConfig $rectorConfig): void {
    $rectorConfig->ruleWithConfiguration(Some\FirstRector::class, [
        new ChangeMethodVisibility('A', 'b', Visibility::PRIVATE),
    ]);
    $rectorConfig->ruleWithConfiguration(Some\SecondRector::class, [
        new ArgumentAdder('A', 'b', position: 1, argumentDefaultValue: ['z' => -1, 'a' => [true, 1.5]], argumentType: new UnionType([new ObjectType('C'), new NullType()])),
    ]);
};
",
        );
        assert_eq!(
            project.entries(),
            vec![
                (
                    r"Some\FirstRector".to_string(),
                    Ok(json!([{
                        "@class": r"Rector\Visibility\ValueObject\ChangeMethodVisibility",
                        "class": "A",
                        "method": "b",
                        "visibility": 4,
                    }]))
                ),
                (
                    r"Some\SecondRector".to_string(),
                    Ok(json!([{
                        "@class": r"Rector\Arguments\ValueObject\ArgumentAdder",
                        "class": "A",
                        "method": "b",
                        "position": 1,
                        "argumentDefaultValue": {"z": -1, "a": [true, 1.5]},
                        "argumentType": {
                            "@class": r"PHPStan\Type\UnionType",
                            "types": [
                                {"@class": r"PHPStan\Type\ObjectType", "className": "C"},
                                {"@class": r"PHPStan\Type\NullType"},
                            ],
                        },
                    }]))
                ),
            ]
        );
    }

    #[test]
    fn merges_configurations_of_one_rule_in_call_order() {
        let project = Project::configured(
            "merge",
            "->withConfiguredRule(ListRector::class, ['a'])
            ->withConfiguredRule(MapRector::class, ['a' => 'b', 'c' => 'd'])
            ->withConfiguredRule(ListRector::class, ['b'])
            ->withConfiguredRule(MapRector::class, ['a' => 'z'])",
        );
        assert_eq!(
            project.entries(),
            vec![
                ("ListRector".to_string(), Ok(json!(["a", "b"]))),
                ("MapRector".to_string(), Ok(json!({"a": "z", "c": "d"}))),
            ]
        );
    }

    #[test]
    fn leaves_out_annotations_of_the_skipped_attributes() {
        let project = Project::configured(
            "skip-attributes",
            r"->withConfiguredRule(\Rector\Php80\Rector\Class_\AnnotationToAttributeRector::class, [
                new \Rector\Php80\ValueObject\AnnotationToAttribute('OldName1', 'NewName1'),
                new \Rector\Php80\ValueObject\AnnotationToAttribute('OldName2', 'NewName2'),
                new \Rector\Php80\ValueObject\AnnotationToAttribute('\Foo'),
            ])
            ->withSkip(attributes: ['\OldName1', 'Foo'])",
        );
        assert_eq!(
            project.entries(),
            vec![(
                ANNOTATION_TO_ATTRIBUTE_RECTOR.to_string(),
                Ok(
                    json!([{"@class": r"Rector\Php80\ValueObject\AnnotationToAttribute", "tag": "OldName2", "attributeClass": "NewName2"}])
                )
            )]
        );
    }

    #[test]
    fn reads_variables_spreads_and_loops() {
        let project = Project::new(
            "variables",
            "<?php
$config = RectorConfig::configure();
$base = ['A' => 'B'];
foreach (['C' => 'D', 'E' => 'F'] as $old => $new) {
    $config->withConfiguredRule(LoopRector::class, [$old => $new]);
}
return $config->withConfiguredRule(SpreadRector::class, [...$base, 'G' => 'H']);",
        );
        assert_eq!(
            project.entries(),
            vec![
                ("LoopRector".to_string(), Ok(json!({"C": "D", "E": "F"}))),
                ("SpreadRector".to_string(), Ok(json!({"A": "B", "G": "H"}))),
            ]
        );
    }

    #[test]
    fn reads_appended_items() {
        let project = Project::new(
            "appended",
            "<?php
$config = RectorConfig::configure();
$a = ['a'];
$a[] = 'b';
array_push($a, 'c', 'd');
return $config->withConfiguredRule(SomeRector::class, $a);",
        );
        assert_eq!(
            project.entries(),
            vec![("SomeRector".to_string(), Ok(json!(["a", "b", "c", "d"])))]
        );
    }

    #[test]
    fn reports_configuration_that_is_not_static() {
        for (name, config) in [
            ("call", "$config->withConfiguredRule(SomeRector::class, load());"),
            ("item", "$config->withConfiguredRule(SomeRector::class, ['a', load()]);"),
            (
                "spread",
                "$config->withConfiguredRule(SomeRector::class, ['a', ...load()]);",
            ),
            (
                "object",
                "$config->withConfiguredRule(SomeRector::class, [new Unknown('a')]);",
            ),
            (
                "constant",
                "$config->withConfiguredRule(SomeRector::class, [Unknown::NAME]);",
            ),
            (
                "append-in-condition",
                "$a = ['a']; if (x()) { $a[] = 'b'; } $config->withConfiguredRule(SomeRector::class, $a);",
            ),
            (
                "push-unknown",
                "$a = ['a']; array_push($a, ...load()); $config->withConfiguredRule(SomeRector::class, $a);",
            ),
            (
                "shift",
                "$a = ['a']; array_shift($a); $config->withConfiguredRule(SomeRector::class, $a);",
            ),
            (
                "plus",
                "$a = ['a']; $a += load(); $config->withConfiguredRule(SomeRector::class, $a);",
            ),
            (
                "derived",
                "$a = []; if (x()) { $a = ['a']; } $b = [$a]; $config->withConfiguredRule(SomeRector::class, $b);",
            ),
            (
                "condition",
                "if (x()) { $config->withConfiguredRule(SomeRector::class, ['a']); }",
            ),
            (
                "loop",
                "foreach (load() as $a) { $config->withConfiguredRule(SomeRector::class, ['a']); }",
            ),
            (
                "version",
                "$config->ruleWithConfigurationPhpVersionBound(SomeRector::class, ['a'], 80000);",
            ),
            (
                "partly",
                "$config->withConfiguredRule(SomeRector::class, ['a'])->withConfiguredRule(SomeRector::class, load());",
            ),
        ] {
            let entries = Project::new(name, &format!("<?php\n{config}")).entries();
            let [(class, Err(error))] = entries.as_slice() else {
                panic!("{name}: {entries:?}");
            };
            assert_eq!(class, "SomeRector", "{name}");
            assert!(
                error.contains("rector.php:2: cannot read the configuration of SomeRector"),
                "{name}: {error}"
            );
        }
    }

    #[test]
    fn warns_about_other_config_files() {
        let loading_lines = |config: &str| {
            let source = format!("<?php use Rector\\Set\\ValueObject\\SetList;\n{config};");
            rectorphp::parse_source(source.as_bytes(), Path::new("/project")).loading_lines
        };
        for config in [
            "$config->import(__DIR__ . '/rules.php')",
            "$config->sets([__DIR__ . '/rules.php'])",
            "$config->withSets([SetList::DEAD_CODE, __DIR__ . '/rules.php'])",
            "$config->withSets([\\App\\OwnSetList::RULES])",
            "$config->withSets(load())",
            "if (x()) { $config->import('rules.php'); }",
            "foreach (load() as $set) { $config->import($set); }",
        ] {
            assert_eq!(loading_lines(config), [2], "{config}");
        }
        for config in [
            "$config->withSets([SetList::DEAD_CODE])",
            "$config->import(SetList::DEAD_CODE)",
            "$config->withSets([])",
            "$config->withPreparedSets(deadCode: true)",
        ] {
            assert!(loading_lines(config).is_empty(), "{config}");
        }

        let mut rector_php = RectorPhp::default();
        assert_eq!(rector_php.loading_warning(), None);
        rector_php.loading_lines = vec![3, 5];
        assert_eq!(
            rector_php.loading_warning().as_deref(),
            Some("loads other config files with import() or sets on line 3, 5, rules configured there are not read")
        );
    }

    #[test]
    fn runs_a_rule_with_its_configuration() {
        let project = Project::configured(
            "run",
            r"->withConfiguredRule(\Rector\Renaming\Rector\Name\RenameClassRector::class, ['App\Old' => 'App\Fresh'])",
        );
        for rule_name in [
            "RenameClassRector",
            "rename-class",
            r"Rector\Renaming\Rector\Name\RenameClassRector",
        ] {
            let rules = project.named(rule_name).expect("configured rule");
            assert_eq!(rules.len(), 1);
            assert_rule(rules[0].as_ref(), r"<?php new \App\Old();", r"<?php new \App\Fresh();");
        }
    }

    #[test]
    fn renames_a_method_of_a_class_renamed_before() {
        let project = Project::configured(
            "both",
            r"->withConfiguredRule(\Rector\Renaming\Rector\Name\RenameClassRector::class, ['App\A' => 'App\B'])
            ->withConfiguredRule(\Rector\Renaming\Rector\MethodCall\RenameMethodRector::class, [
                new \Rector\Renaming\ValueObject\MethodCallRename('App\B', 'x', 'y'),
            ])",
        );
        let rules = project.configured_rules();
        let rules: Vec<_> = rules.into_iter().flatten().collect();
        assert_eq!(rules.len(), 2);
        let source = r"<?php function f(\App\A $a) { $a->x(); }";
        crate::testing::with_root(source, |arena, root| {
            crate::rector::Rector::new(rules).process(arena, root);
            assert_eq!(crate::testing::print(root), r"<?php function f(\App\B $a) { $a->y(); }");
        });
    }

    #[test]
    fn a_configured_rule_replaces_the_one_of_a_set() {
        let project = Project::configured(
            "replace",
            r"->withConfiguredRule(\Rector\Php55\Rector\String_\StringClassNameToClassConstantRector::class, ['App\Kept'])",
        );
        let data = ProjectCollector::default().finish();
        let rule_names = ["StringClassNameToClassConstantRector".to_string()];
        let configured = named_rules(
            Vec::new(),
            Some(&project.rector_php()),
            &rule_names,
            &data,
            &mut Vec::new(),
        )
        .expect("configured rule");
        let rules = crate::set::rules(&["php55".to_string()], &rule_names, configured, &data).expect("rules");
        let same: Vec<_> = rules
            .iter()
            .filter(|rule| rule.name() == "class-string-to-class-constant")
            .collect();
        assert_eq!(same.len(), 1);
        let source = r"<?php use App\Kept; return 'App\Kept';";
        assert_rule(same[0].as_ref(), source, source);
    }

    #[test]
    fn names_the_missing_configuration() {
        let project = Project::configured("missing", "->withRules([])");
        for (_, rule, needs_configuration) in CONFIGURABLE_RULES {
            let rules = project.named(rule);
            if *needs_configuration {
                assert!(error(rules).contains("withConfiguredRule("), "{rule}");
            } else {
                assert!(rules.expect("optional configuration").is_empty(), "{rule}");
            }
        }
    }

    #[test]
    fn refuses_configuration_the_rule_would_pass_over() {
        for (name, rule, configuration) in [
            (
                "type",
                r"Rector\TypeDeclaration\Rector\ClassMethod\AddReturnTypeDeclarationRector",
                r"[new \Rector\TypeDeclaration\ValueObject\AddReturnTypeDeclaration('A', 'b', new \PHPStan\Type\NullType())]",
            ),
            (
                "flag",
                r"Rector\Php80\Rector\Class_\ClassPropertyAssignToConstructorPromotionRector",
                "['inline_public' => 'yes']",
            ),
            ("mixed", RENAME_CLASS_RECTOR, "['A' => 'B', 'C']"),
        ] {
            let project = Project::configured(name, &format!(r"->withConfiguredRule(\{rule}::class, {configuration})"));
            assert!(
                error(project.named(rule)).contains("invalid configuration of"),
                "{name}"
            );
        }
    }

    #[test]
    fn reports_a_config_that_does_not_parse() {
        let project = Project::new("broken", "<?php return RectorConfig::configure(");
        assert!(error(project.named("RenameClassRector")).ends_with("parse error"));
    }

    #[test]
    fn builds_every_configured_rule() {
        let calls: String = CONFIGURABLE_RULES
            .iter()
            .map(|(class, ..)| format!(r"->withConfiguredRule(\{class}::class, [])"))
            .collect();
        let project = Project::configured(
            "all",
            &format!(r"{calls}->withConfiguredRule(\App\OwnRector::class, [])"),
        );
        let rules = project.configured_rules();
        assert_eq!(rules.len(), CONFIGURABLE_RULES.len() + 1);
        for ((_, name, _), rule) in CONFIGURABLE_RULES.iter().zip(&rules) {
            assert_eq!(rule.as_ref().ok().map(|rule| rule.name()), Some(*name));
        }
        let Some(Err(unrunnable)) = rules.last() else {
            panic!("a rule without a port is reported");
        };
        assert!(unrunnable.reason.contains(r"App\OwnRector"));
    }

    #[test]
    fn runs_the_rules_of_a_set_apart_from_the_unnamed_ones_of_the_file() {
        let configured = |name: &str, new: &str| {
            let calls = format!(
                "->withConfiguredRule(\\Rector\\Renaming\\Rector\\MethodCall\\RenameMethodRector::class, [new \\Rector\\Renaming\\ValueObject\\MethodCallRename('A', 'x', '{new}')])->withConfiguredRule(\\Rector\\Renaming\\Rector\\Name\\RenameClassRector::class, ['A' => 'B'])"
            );
            Project::configured(name, &calls)
        };
        let set = configured("set-calls", "fromSet").rector_php().configured;
        let file = configured("set-calls-file", "fromFile");
        let names = |rule_names: &[String]| -> Vec<&'static str> {
            let calls = set.iter().take(1).cloned().collect();
            let data = ProjectCollector::default().finish();
            named_rules(calls, Some(&file.rector_php()), rule_names, &data, &mut Vec::new())
                .expect("rules")
                .iter()
                .map(|rule| rule.name())
                .collect()
        };
        assert_eq!(names(&[]), ["rename-method"]);
        // merged with the configuration of the file, once
        assert_eq!(names(&["rename-method".to_string()]), ["rename-method"]);
        assert_eq!(names(&["rename-class".to_string()]), ["rename-class", "rename-method"]);
    }

    #[test]
    fn builds_the_rules_every_set_configures() {
        for (set_name, sources) in crate::rectorconfig::CONFIGURING_SETS {
            for source in *sources {
                let project = Project::new(&format!("set-{set_name}"), source);
                let rules = project.configured_rules();
                assert!(!rules.is_empty(), "{set_name}");
                for rule in rules {
                    if let Err(unrunnable) = rule {
                        panic!("{set_name}: {}", unrunnable.reason);
                    }
                }
            }
        }
    }

    #[test]
    fn maps_each_rector_class_to_its_rule() {
        let known_rules: Vec<&'static str> = CONFIGURABLE_RULES.iter().map(|(_, rule, _)| *rule).collect();
        for (class, rule, _) in CONFIGURABLE_RULES {
            assert_eq!(rectorskip::rector_rule_names(class, &known_rules), [*rule]);
        }
    }
}
