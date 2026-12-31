//! Turns configured docblock tags of a PHPUnit test class or method into
//! attributes taking the tag value - `@backupGlobals enabled` into
//! `#[BackupGlobals(true)]`. A value map translates the value; a class-level
//! conversion puts a method's attribute on its class. Requires PHP 8.0+.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Arena, Node};
use php_parser::version::Version;
use serde_json::Value;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::phpunit::{
    DocTags, TestClasses, append_unique_attributes, attribute_value, one_line_value, parse_attributes,
};

const ANNOTATION_WITH_VALUE_TO_ATTRIBUTE_CLASS: &str = "Rector\\PHPUnit\\ValueObject\\AnnotationWithValueToAttribute";

struct Conversion {
    annotation_name: String,
    attribute_class: String,
    /// The printed attribute value by the lowercased tag value.
    value_map: Option<HashMap<String, String>>,
    is_on_class_level: bool,
}

/// Moves configured tags with a value onto attributes.
#[derive(Default)]
pub struct AnnotationWithValueToAttribute {
    pub php_version: Option<Version>,
    conversions: Vec<Conversion>,
    class_registry: Option<Arc<Registry>>,
}

impl AnnotationWithValueToAttribute {
    pub fn new(php_version: Option<Version>) -> Self {
        AnnotationWithValueToAttribute {
            php_version,
            conversions: Vec::new(),
            class_registry: None,
        }
    }

    /// Judges test cases by the project-wide class hierarchy.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }

    /// Reads a JSON list of AnnotationWithValueToAttribute objects.
    pub fn configure(&mut self, configuration: &str) -> Result<(), String> {
        let items: Vec<Value> = serde_json::from_str(configuration).map_err(|error| error.to_string())?;
        self.conversions.clear();
        for item in items {
            let field = |name: &str| item.get(name).and_then(Value::as_str).unwrap_or_default().to_string();
            let class = field("@class");
            if class != ANNOTATION_WITH_VALUE_TO_ATTRIBUTE_CLASS {
                return Err(format!("unsupported configuration {class:?}"));
            }
            let annotation_name = field("annotationName");
            let attribute_class = field("attributeClass");
            if annotation_name.is_empty() || attribute_class.is_empty() {
                return Err(
                    "annotation with value to attribute needs an annotation name and an attribute class".to_string(),
                );
            }
            self.conversions.push(Conversion {
                annotation_name,
                attribute_class: attribute_class
                    .strip_prefix('\\')
                    .unwrap_or(&attribute_class)
                    .to_string(),
                value_map: read_value_map(item.get("valueMap"))?,
                is_on_class_level: item.get("isOnClassLevel").and_then(Value::as_bool).unwrap_or_default(),
            });
        }
        Ok(())
    }

    /// Converts the tags of node, returning the attribute texts it gives and
    /// those that go on its class.
    fn texts(&self, doc_tags: &mut DocTags, is_class: bool) -> (Vec<String>, Vec<String>) {
        let mut own_texts = Vec::new();
        let mut class_texts = Vec::new();
        for conversion in &self.conversions {
            let tags: Vec<_> = doc_tags
                .named(&conversion.annotation_name)
                .into_iter()
                .cloned()
                .collect();
            for tag in &tags {
                let Some(value) = one_line_value(tag) else {
                    continue;
                };
                let printed = match &conversion.value_map {
                    Some(value_map) => match value_map.get(&value.to_lowercase()) {
                        Some(printed) => printed.clone(),
                        None => continue,
                    },
                    None => attribute_value(value),
                };
                let text = format!("\\{}({printed})", conversion.attribute_class);
                if conversion.is_on_class_level && !is_class {
                    class_texts.push(text);
                } else {
                    own_texts.push(text);
                }
                doc_tags.remove(tag);
            }
        }
        (own_texts, class_texts)
    }

    /// Converts the tags of a class or method, returning the groups that go on
    /// its class, marking changed when it rewrites node.
    fn refactor<'a>(&self, arena: &'a Arena, node: &mut Node<'a>, is_class: bool, changed: &mut bool) -> Vec<Node<'a>> {
        let Some(mut doc_tags) = DocTags::read(node) else {
            return Vec::new();
        };
        let (own_texts, class_texts) = self.texts(&mut doc_tags, is_class);
        if own_texts.is_empty() && class_texts.is_empty() {
            return Vec::new();
        }
        let Some(own_groups) = parse_attributes(arena, &own_texts) else {
            return Vec::new();
        };
        let Some(class_groups) = parse_attributes(arena, &class_texts) else {
            return Vec::new();
        };
        *changed = true;
        doc_tags.write(arena, node);
        append_unique_attributes(arena, node, own_groups);
        class_groups
    }
}

/// Reads the map of tag values to attribute values; PHP dumps an empty one as
/// a list.
fn read_value_map(raw: Option<&Value>) -> Result<Option<HashMap<String, String>>, String> {
    let values = match raw {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::Array(items)) if items.is_empty() => return Ok(None),
        Some(Value::Object(values)) => values,
        Some(_) => return Err("expected a map of annotation values to attribute values".to_string()),
    };
    let mut value_map = HashMap::new();
    for (key, value) in values {
        let printed = match value {
            Value::Bool(typed) => typed.to_string(),
            Value::String(typed) => attribute_value(typed),
            Value::Number(number) => match number.as_i64() {
                Some(integer) => integer.to_string(),
                None => match number.as_f64() {
                    Some(float) if float == (float as i64) as f64 => (float as i64).to_string(),
                    _ => return Err(format!("unsupported value {number} of {key:?}")),
                },
            },
            Value::Null => "null".to_string(),
            _ => return Err(format!("unsupported value of {key:?}")),
        };
        value_map.insert(key.clone(), printed);
    }
    Ok(Some(value_map))
}

impl Rule for AnnotationWithValueToAttribute {
    fn name(&self) -> &'static str {
        "annotation-with-value-to-attribute"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self.conversions.is_empty()
            || self
                .php_version
                .is_some_and(|version| version.less(&Version::new(8, 0)))
        {
            return false;
        }
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let arena = context.arena;
        let mut changed = false;
        test_classes.each_mut(root, &mut |class_node| {
            let mut class_groups = self.refactor(arena, class_node, true, &mut changed);
            if let Node::StmtClass(class) = class_node {
                for statement in class.stmts.iter_mut().flatten() {
                    if matches!(statement, Node::StmtClassMethod(_)) {
                        class_groups.extend(self.refactor(arena, statement, false, &mut changed));
                    }
                }
            }
            if !class_groups.is_empty() {
                append_unique_attributes(arena, class_node, class_groups);
            }
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::AnnotationWithValueToAttribute;

    fn check(source: &str, expected: &str) {
        let mut rule = AnnotationWithValueToAttribute::new(None);
        let configuration = r#"[
		{"@class": "Rector\\PHPUnit\\ValueObject\\AnnotationWithValueToAttribute", "annotationName": "backupGlobals", "attributeClass": "PHPUnit\\Framework\\Attributes\\BackupGlobals", "valueMap": {"enabled": true, "disabled": false}, "isOnClassLevel": false},
		{"@class": "Rector\\PHPUnit\\ValueObject\\AnnotationWithValueToAttribute", "annotationName": "dataProvider", "attributeClass": "PHPUnit\\Framework\\Attributes\\DataProvider", "valueMap": [], "isOnClassLevel": false},
		{"@class": "Rector\\PHPUnit\\ValueObject\\AnnotationWithValueToAttribute", "annotationName": "uses", "attributeClass": "PHPUnit\\Framework\\Attributes\\UsesClass", "valueMap": [], "isOnClassLevel": true},
		{"@class": "Rector\\PHPUnit\\ValueObject\\AnnotationWithValueToAttribute", "annotationName": "testdox", "attributeClass": "PHPUnit\\Framework\\Attributes\\TestDox", "valueMap": [], "isOnClassLevel": false}
	]"#;
        rule.configure(configuration).expect("configure");
        rustor_base::testing::assert_rule(&rule, source, expected);
    }

    #[test]
    fn skip_not_in_test() {
        let source = r#"<?php

final class SkipNotInTest
{
    /**
     * @uses Foo::Bar
     */
    public function run()
    {
    }
}"#;
        check(source, source);
    }

    #[test]
    fn skip_uses_in_anonymous_class() {
        let source = r#"<?php

use PHPUnit\Framework\TestCase;

final class SkipUsedInAnonymousClassTest extends TestCase
{
    public function someTest()
    {
        new class {
            /**
             * @uses Foo::Bar
             */
            public function run()
            {
            }
        };
    }
}"#;
        check(source, source);
    }

    #[test]
    fn some_test() {
        check(
            r#"<?php

use PHPUnit\Framework\TestCase;

/**
 * @backupGlobals enabled
 * @backupGlobals ENABLED
 * @backupGlobals disabled
 * @backupGlobals DISABLED
 */
final class SomeTest extends TestCase
{
}"#,
            r#"<?php

use PHPUnit\Framework\TestCase;

#[\PHPUnit\Framework\Attributes\BackupGlobals(true)]
#[\PHPUnit\Framework\Attributes\BackupGlobals(false)]
final class SomeTest extends TestCase
{
}"#,
        );
    }

    #[test]
    fn testdox_multi_double_colon() {
        check(
            r#"<?php

use PHPUnit\Framework\TestCase;

final class TestdoxMultiDoubleColon extends TestCase
{
    /**
     * @testdox ::property is true ::property2 is true as well
     */
    public function myAwesomeTest(): void
    {
    }
}"#,
            r#"<?php

use PHPUnit\Framework\TestCase;

final class TestdoxMultiDoubleColon extends TestCase
{
    #[\PHPUnit\Framework\Attributes\TestDox('::property is true ::property2 is true as well')]
    public function myAwesomeTest(): void
    {
    }
}"#,
        );
    }

    #[test]
    fn testdox_single() {
        check(
            r#"<?php

use PHPUnit\Framework\TestCase;

final class TestdoxSingle extends TestCase
{
    /**
     * @testdox ::property is true
     */
    public function myAwesomeTest(): void
    {
    }
}"#,
            r#"<?php

use PHPUnit\Framework\TestCase;

final class TestdoxSingle extends TestCase
{
    #[\PHPUnit\Framework\Attributes\TestDox('::property is true')]
    public function myAwesomeTest(): void
    {
    }
}"#,
        );
    }

    #[test]
    fn uses_in_test() {
        check(
            r#"<?php

use PHPUnit\Framework\TestCase;

final class UsesInTest extends TestCase
{
    /**
     * @uses Foo::Bar
     */
    public function run()
    {
    }
}"#,
            r#"<?php

use PHPUnit\Framework\TestCase;

#[\PHPUnit\Framework\Attributes\UsesClass(Foo::Bar)]
final class UsesInTest extends TestCase
{
    public function run()
    {
    }
}"#,
        );
    }

    #[test]
    fn with_a_data_provider() {
        check(
            r#"<?php

use PHPUnit\Framework\TestCase;

final class WithADataProvider extends TestCase
{
    /**
     * @dataProvider provideData()
     */
    public function test()
    {

    }
}"#,
            r#"<?php

use PHPUnit\Framework\TestCase;

final class WithADataProvider extends TestCase
{
    #[\PHPUnit\Framework\Attributes\DataProvider('provideData()')]
    public function test()
    {

    }
}"#,
        );
    }

    #[test]
    fn existing_attribute() {
        check(
            r#"<?php

namespace Rector\PHPUnit\Tests\AnnotationsToAttributes\Rector\Class_\AnnotationWithValueToAttributeRector\Fixture;

use PHPUnit\Framework\Attributes\BackupGlobals;
use PHPUnit\Framework\Attributes\UsesClass;
use PHPUnit\Framework\TestCase;

/**
 * @backupGlobals enabled
 * @uses \stdClass
 */
#[BackupGlobals(true), UsesClass('\stdClass')]
final class ExistingAttribute extends TestCase
{
    /**
     * @backupGlobals disabled
     * @testdox Some description
     */
    #[\PHPUnit\Framework\Attributes\BackupGlobals(false)]
    public function test()
    {
    }
}"#,
            r#"<?php

namespace Rector\PHPUnit\Tests\AnnotationsToAttributes\Rector\Class_\AnnotationWithValueToAttributeRector\Fixture;

use PHPUnit\Framework\Attributes\BackupGlobals;
use PHPUnit\Framework\Attributes\UsesClass;
use PHPUnit\Framework\TestCase;

#[BackupGlobals(true), UsesClass('\stdClass')]
final class ExistingAttribute extends TestCase
{
    #[\PHPUnit\Framework\Attributes\BackupGlobals(false)]
    #[\PHPUnit\Framework\Attributes\TestDox('Some description')]
    public function test()
    {
    }
}"#,
        );
    }
}
