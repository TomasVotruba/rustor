//! Turns the `@covers` and `@coversDefaultClass` docblock tags of a PHPUnit test
//! class and its methods into `#[CoversClass]`, `#[CoversTrait]`,
//! `#[CoversMethod]` and `#[CoversFunction]` attributes on the class - port of
//! Rector's CoversAnnotationWithValueToAttributeRector. A `::method` tag reads
//! against the default class; on the class itself it is dropped, as in Rector.
//! Requires PHP 8.0+.
//!
//! A covered name is read as a trait only when the file or the project declares
//! it as one. Unlike Rector, a method's `@covers` that cannot be converted is
//! kept rather than dropped.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Arena, Node};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::attributes_resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrineannotation::Tag;
use rustor_base::rule::internal::nodewalk::inspect;
use rustor_base::rule::internal::phpunit::{
    DocTags, TestClasses, append_attributes, attribute as attribute_text, attribute_value, parse_attributes,
};

/// Replaces the covers tags with attributes.
pub struct CoversAnnotationToAttribute {
    pub php_version: Option<Version>,
    collector: Option<Arc<Collector>>,
    class_registry: Option<Arc<Registry>>,
}

impl CoversAnnotationToAttribute {
    pub fn new(php_version: Option<Version>) -> Self {
        CoversAnnotationToAttribute {
            php_version,
            collector: None,
            class_registry: None,
        }
    }

    /// Also reads traits declared in other files.
    pub fn with_collector(php_version: Option<Version>, collector: Arc<Collector>) -> Self {
        CoversAnnotationToAttribute {
            php_version,
            collector: Some(collector),
            class_registry: None,
        }
    }

    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for CoversAnnotationToAttribute {
    fn name(&self) -> &'static str {
        "covers-annotation-to-attribute"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 0)))
        {
            return false;
        }
        let mut traits = HashSet::new();
        inspect(root, &mut |node| {
            if let Node::StmtTrait(declaration) = node
                && let Some(name) = attributes_resolved_name(&declaration.attributes)
            {
                traits.insert(name.to_lowercase());
            }
            true
        });
        let is_trait = |name: &str| {
            let name = name.trim_start_matches('\\').to_lowercase();
            traits.contains(&name)
                || self
                    .collector
                    .as_ref()
                    .is_some_and(|collector| collector.is_trait(&name))
        };
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let mut changed = false;
        test_classes.each_mut(root, &mut |class| changed |= refactor(context.arena, class, &is_trait));
        changed
    }
}

/// The attribute texts of a class, dropping a repeated covered name as Rector's
/// keyed arrays do.
#[derive(Default)]
struct Attributes {
    texts: Vec<String>,
    seen: HashSet<String>,
}

impl Attributes {
    fn add(&mut self, key: &str, text: String) {
        if !key.is_empty() && !self.seen.insert(key.to_string()) {
            return;
        }
        self.texts.push(text);
    }
}

fn refactor<'a>(arena: &'a Arena, class_node: &mut Node<'a>, is_trait: &dyn Fn(&str) -> bool) -> bool {
    let mut collected = Attributes::default();
    // the class itself as None, a method by its statement index
    let mut changed: Vec<(Option<usize>, DocTags)> = Vec::new();

    let mut default_class = String::new();
    if let Some(mut doc_tags) = DocTags::read(class_node) {
        let mut touched = false;
        for tag in named(&doc_tags, "coversDefaultClass") {
            let Some(value) = covered_value(&tag.description) else {
                continue;
            };
            if value.contains("::") {
                continue;
            }
            collected.add("", class_attribute(value, is_trait));
            if default_class.is_empty() {
                default_class = format!("\\{}", value.trim_start_matches('\\'));
            }
            doc_tags.remove(&tag);
            touched = true;
        }
        for tag in named(&doc_tags, "covers") {
            let Some(value) = covered_value(&tag.description) else {
                continue;
            };
            if value.starts_with('\\') || (default_class.is_empty() && value.starts_with("::")) {
                collected.add(value, attribute(value, is_trait));
            } else if default_class.is_empty() || !value.starts_with("::") {
                continue;
            }
            doc_tags.remove(&tag);
            touched = true;
        }
        if touched {
            changed.push((None, doc_tags));
        }
    }

    let Node::StmtClass(class) = &*class_node else {
        return false;
    };
    for (index, statement) in class.stmts.iter().flatten().enumerate() {
        if !matches!(statement, Node::StmtClassMethod(_)) {
            continue;
        }
        let Some(mut doc_tags) = DocTags::read(statement) else {
            continue;
        };
        let mut touched = false;
        for tag in named(&doc_tags, "covers") {
            let Some(value) = covered_value(&tag.description) else {
                continue;
            };
            if !value.starts_with('\\') && !value.starts_with("::") {
                continue;
            }
            let value = if !default_class.is_empty() && value.starts_with("::") {
                format!("{default_class}{value}")
            } else {
                value.to_string()
            };
            collected.add(&value, attribute(&value, is_trait));
            doc_tags.remove(&tag);
            touched = true;
        }
        if touched {
            changed.push((Some(index), doc_tags));
        }
    }
    if changed.is_empty() {
        return false;
    }

    let Some(groups) = parse_attributes(arena, &collected.texts) else {
        return false;
    };
    for (index, mut doc_tags) in changed {
        match index {
            None => doc_tags.write(arena, class_node),
            Some(index) => {
                if let Node::StmtClass(class) = class_node
                    && let Some(statement) = class.stmts.as_mut().and_then(|statements| statements.get_mut(index))
                {
                    doc_tags.write(arena, statement);
                }
            }
        }
    }
    append_attributes(arena, class_node, groups);
    true
}

fn named(doc_tags: &DocTags, name: &str) -> Vec<Tag> {
    doc_tags.named(name).into_iter().cloned().collect()
}

/// A tag value naming one class, method or function.
fn covered_value(description: &str) -> Option<&str> {
    let value = description.trim();
    (!value.is_empty() && !value.contains([' ', '\t', '\n'])).then_some(value)
}

fn attribute(value: &str, is_trait: &dyn Fn(&str) -> bool) -> String {
    if let Some(function) = value.strip_prefix("::") {
        return attribute_text(
            "CoversFunction",
            &[attribute_value(function.trim_matches([':', '(', ')']))],
        );
    }
    if let Some(index) = value.rfind("::") {
        let class_name = &value[..index];
        let method_name = value[index + 2..].strip_suffix("()").unwrap_or(&value[index + 2..]);
        return attribute_text(
            "CoversMethod",
            &[
                attribute_value(&format!("{class_name}::class")),
                attribute_value(method_name),
            ],
        );
    }
    class_attribute(value, is_trait)
}

fn class_attribute(value: &str, is_trait: &dyn Fn(&str) -> bool) -> String {
    let name = if is_trait(value) { "CoversTrait" } else { "CoversClass" };
    attribute_text(name, &[attribute_value(&format!("{value}::class"))])
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::CoversAnnotationToAttribute;
    use rustor_base::testing::{apply_and_print, assert_rule, collector};

    #[test]
    fn covers_class_default() {
        assert_rule(
            &CoversAnnotationToAttribute::new(None),
            r#"<?php

use PHPUnit\Framework\TestCase;

/**
 * @coversDefaultClass \Rector\PHPUnit\Tests\AnnotationsToAttributes\Rector\Class_\CoversAnnotationWithValueToAttributeRector\Source\ExistingClass
 * @covers ::__construct
 */
final class CoversClassDefault extends TestCase
{
    /**
     * @covers ::foo
     * @covers \Rector\PHPUnit\Tests\AnnotationsToAttributes\Rector\Class_\CoversAnnotationWithValueToAttributeRector\Source\HelperClass
     */
    public function testFoo()
    {
    }

    /**
     * @covers ::bar
     * @covers \Rector\PHPUnit\Tests\AnnotationsToAttributes\Rector\Class_\CoversAnnotationWithValueToAttributeRector\Source\HelperClass
     */
    public function testBar()
    {
    }
}"#,
            r#"<?php

use PHPUnit\Framework\TestCase;

#[\PHPUnit\Framework\Attributes\CoversClass(\Rector\PHPUnit\Tests\AnnotationsToAttributes\Rector\Class_\CoversAnnotationWithValueToAttributeRector\Source\ExistingClass::class)]
#[\PHPUnit\Framework\Attributes\CoversMethod(\Rector\PHPUnit\Tests\AnnotationsToAttributes\Rector\Class_\CoversAnnotationWithValueToAttributeRector\Source\ExistingClass::class, 'foo')]
#[\PHPUnit\Framework\Attributes\CoversClass(\Rector\PHPUnit\Tests\AnnotationsToAttributes\Rector\Class_\CoversAnnotationWithValueToAttributeRector\Source\HelperClass::class)]
#[\PHPUnit\Framework\Attributes\CoversMethod(\Rector\PHPUnit\Tests\AnnotationsToAttributes\Rector\Class_\CoversAnnotationWithValueToAttributeRector\Source\ExistingClass::class, 'bar')]
final class CoversClassDefault extends TestCase
{
    public function testFoo()
    {
    }

    public function testBar()
    {
    }
}"#,
        );
    }

    #[test]
    fn covers_class() {
        assert_rule(
            &CoversAnnotationToAttribute::new(None),
            r#"<?php

use PHPUnit\Framework\TestCase;

/**
 * @covers \Rector\PHPUnit\Tests\AnnotationsToAttributes\Rector\Class_\CoversAnnotationWithValueToAttributeRector\Source\ExistingClass
 * @covers \Rector\PHPUnit\Tests\AnnotationsToAttributes\Rector\Class_\CoversAnnotationWithValueToAttributeRector\Source\AnotherExistingClass::someMethod
 */
final class CoversClass extends TestCase
{
    public function test()
    {
    }
}"#,
            r#"<?php

use PHPUnit\Framework\TestCase;

#[\PHPUnit\Framework\Attributes\CoversClass(\Rector\PHPUnit\Tests\AnnotationsToAttributes\Rector\Class_\CoversAnnotationWithValueToAttributeRector\Source\ExistingClass::class)]
#[\PHPUnit\Framework\Attributes\CoversMethod(\Rector\PHPUnit\Tests\AnnotationsToAttributes\Rector\Class_\CoversAnnotationWithValueToAttributeRector\Source\AnotherExistingClass::class, 'someMethod')]
final class CoversClass extends TestCase
{
    public function test()
    {
    }
}"#,
        );
    }

    #[test]
    fn covers_function_method() {
        assert_rule(
            &CoversAnnotationToAttribute::new(None),
            r#"<?php

use PHPUnit\Framework\TestCase;

final class CoversFunctionMethod extends TestCase
{
    /**
     * @covers ::someFunction()
     */
    public function testOne(): void
    {
    }

    /**
     * @covers ::someFunction()
     */
    public function testTwo(): void
    {
    }
}"#,
            r#"<?php

use PHPUnit\Framework\TestCase;

#[\PHPUnit\Framework\Attributes\CoversFunction('someFunction')]
final class CoversFunctionMethod extends TestCase
{
    public function testOne(): void
    {
    }

    public function testTwo(): void
    {
    }
}"#,
        );
    }

    #[test]
    fn covers_method() {
        assert_rule(
            &CoversAnnotationToAttribute::new(None),
            r#"<?php

use PHPUnit\Framework\TestCase;

final class CoversMethod extends TestCase
{
    /**
     * @covers \Rector\PHPUnit\Tests\AnnotationsToAttributes\Rector\Class_\CoversAnnotationWithValueToAttributeRector\Source\ExistingClass
     */
    public function test()
    {
    }

    /**
     * @covers \Rector\PHPUnit\Tests\AnnotationsToAttributes\Rector\Class_\CoversAnnotationWithValueToAttributeRector\Source\AnotherExistingClass::someMethod
     */
    public function test_foo()
    {
    }
}"#,
            r#"<?php

use PHPUnit\Framework\TestCase;

#[\PHPUnit\Framework\Attributes\CoversClass(\Rector\PHPUnit\Tests\AnnotationsToAttributes\Rector\Class_\CoversAnnotationWithValueToAttributeRector\Source\ExistingClass::class)]
#[\PHPUnit\Framework\Attributes\CoversMethod(\Rector\PHPUnit\Tests\AnnotationsToAttributes\Rector\Class_\CoversAnnotationWithValueToAttributeRector\Source\AnotherExistingClass::class, 'someMethod')]
final class CoversMethod extends TestCase
{
    public function test()
    {
    }

    public function test_foo()
    {
    }
}"#,
        );
    }

    #[test]
    fn covers_with_inline_link_and_description() {
        assert_rule(
            &CoversAnnotationToAttribute::new(None),
            r#"<?php

use PHPUnit\Framework\TestCase;

/**
 * @copyright Example {@link https://example.com}. Additional description.
 * @todo Do this.{@link https://example.com}.
 * @covers \Tests\BarController
 */
class CoversWithInlineLinkAndDescription extends TestCase
{
}"#,
            r#"<?php

use PHPUnit\Framework\TestCase;

/**
 * @copyright Example {@link https://example.com}. Additional description.
 * @todo Do this.{@link https://example.com}.
 */
#[\PHPUnit\Framework\Attributes\CoversClass(\Tests\BarController::class)]
class CoversWithInlineLinkAndDescription extends TestCase
{
}"#,
        );
    }

    #[test]
    fn covers_with_inline_link_and_punctuation() {
        assert_rule(
            &CoversAnnotationToAttribute::new(None),
            r#"<?php

use PHPUnit\Framework\TestCase;

/**
 * @copyright Some Value. Something.({@link https://example.com}).
 * @covers \Tests\BarController
 */
class CoversWithInlineLinkAndPunctuation extends TestCase
{
}"#,
            r#"<?php

use PHPUnit\Framework\TestCase;

/**
 * @copyright Some Value. Something.({@link https://example.com}).
 */
#[\PHPUnit\Framework\Attributes\CoversClass(\Tests\BarController::class)]
class CoversWithInlineLinkAndPunctuation extends TestCase
{
}"#,
        );
    }

    #[test]
    fn covers_with_inline_link_tag() {
        assert_rule(
            &CoversAnnotationToAttribute::new(None),
            r#"<?php

use PHPUnit\Framework\TestCase;

/**
 * @copyright Example {@link https://example.com}
 * @covers \Tests\BarController
 */
class CoversWithInlineLinkTag extends TestCase
{
}"#,
            r#"<?php

use PHPUnit\Framework\TestCase;

/**
 * @copyright Example {@link https://example.com}
 */
#[\PHPUnit\Framework\Attributes\CoversClass(\Tests\BarController::class)]
class CoversWithInlineLinkTag extends TestCase
{
}"#,
        );
    }

    #[test]
    fn skip_not_test_class() {
        assert_rule(
            &CoversAnnotationToAttribute::new(None),
            r#"<?php

use PHPUnit\Framework\TestCase;

final class SkipNotTestClass
{
    /**
     * @covers ::someFunction()
     */
    public function test()
    {
    }
}"#,
            r#"<?php

use PHPUnit\Framework\TestCase;

final class SkipNotTestClass
{
    /**
     * @covers ::someFunction()
     */
    public function test()
    {
    }
}"#,
        );
    }

    #[test]
    fn covers_a_trait_the_file_declares() {
        assert_rule(
            &CoversAnnotationToAttribute::new(None),
            r#"<?php

use PHPUnit\Framework\TestCase;

trait ExistingTrait
{
}

/**
 * @covers \ExistingTrait
 */
final class CoversTrait extends TestCase
{
}"#,
            r#"<?php

use PHPUnit\Framework\TestCase;

trait ExistingTrait
{
}

#[\PHPUnit\Framework\Attributes\CoversTrait(\ExistingTrait::class)]
final class CoversTrait extends TestCase
{
}"#,
        );
    }

    #[test]
    fn trait_in_other_file() {
        let collector = collector(&["<?php\nnamespace App;\ntrait Logs {}"]);
        let rule = CoversAnnotationToAttribute::with_collector(None, Arc::new(collector));
        let source = r"<?php

use PHPUnit\Framework\TestCase;

/**
 * @covers \App\Logs
 */
final class LogsTest extends TestCase
{
}";
        let expected = r"<?php

use PHPUnit\Framework\TestCase;

#[\PHPUnit\Framework\Attributes\CoversTrait(\App\Logs::class)]
final class LogsTest extends TestCase
{
}";
        assert_eq!(apply_and_print(&rule, source), expected);
    }

    #[test]
    fn existing_attribute() {
        assert_rule(
            &CoversAnnotationToAttribute::new(None),
            r#"<?php

namespace Rector\PHPUnit\Tests\AnnotationsToAttributes\Rector\Class_\CoversAnnotationWithValueToAttributeRector\Fixture;

use PHPUnit\Framework\Attributes\CoversClass;
use PHPUnit\Framework\TestCase;

/**
 * @covers \stdClass
 * @covers \DateTime
 */
#[CoversClass(\stdClass::class)]
final class ExistingAttribute extends TestCase
{
    public function test()
    {
    }
}"#,
            r#"<?php

namespace Rector\PHPUnit\Tests\AnnotationsToAttributes\Rector\Class_\CoversAnnotationWithValueToAttributeRector\Fixture;

use PHPUnit\Framework\Attributes\CoversClass;
use PHPUnit\Framework\TestCase;

#[CoversClass(\stdClass::class)]
#[\PHPUnit\Framework\Attributes\CoversClass(\DateTime::class)]
final class ExistingAttribute extends TestCase
{
    public function test()
    {
    }
}"#,
        );
    }
}
