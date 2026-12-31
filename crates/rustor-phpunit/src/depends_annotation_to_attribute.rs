//! Turns the `@depends` docblock tag of a PHPUnit test method into the matching
//! attribute - `#[Depends]`, `#[DependsOnClass]`, `#[DependsUsingDeepClone]` or
//! `#[DependsExternal]`. Requires PHP 8.0+.
//!
//! PHPUnit reads a class in the tag as fully qualified; a qualified name gets a
//! leading `\`, as the attribute's `Foo\BarTest::class` would resolve against
//! the file's namespace.
//!
//! When Codeception runs the tests, a same-class `@depends` gets
//! `#[Codeception\Attribute\Depends]`, as Codeception ignores the PHPUnit ones;
//! the other forms keep their tag.

use std::cell::OnceCell;
use std::sync::Arc;

use php_parser::ast::{Node, StmtClass};
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::localcallee;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::phpunit::{
    CODECEPTION_ATTRIBUTES_NAMESPACE, DocTags, TestClasses, append_unique_attributes, attribute, attribute_value,
    one_line_value, parse_attributes, quoted_string, runs_codeception,
};

/// Moves `@depends` tags of test methods to attributes.
#[derive(Default)]
pub struct DependsAnnotationToAttribute {
    php_version: Option<Version>,
    codeception: bool,
    class_registry: Option<Arc<Registry>>,
}

impl DependsAnnotationToAttribute {
    /// Targets the PHP version, none meaning any.
    pub fn new(php_version: Option<Version>) -> Self {
        DependsAnnotationToAttribute {
            php_version,
            codeception: false,
            class_registry: None,
        }
    }

    /// Emits the Codeception attribute whatever the project, else the project of the file decides.
    pub fn codeception(self) -> Self {
        DependsAnnotationToAttribute {
            codeception: true,
            ..self
        }
    }

    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for DependsAnnotationToAttribute {
    fn name(&self) -> &'static str {
        "depends-annotation-to-attribute"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self.php_version.is_some_and(|version| version < Version::new(8, 0)) {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        let codeception = OnceCell::new();
        let codeception =
            || *codeception.get_or_init(|| self.codeception || context.path.is_some_and(runs_codeception));
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        test_classes.each_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return;
            };
            let plans: std::vec::Vec<(usize, DocTags, std::vec::Vec<String>)> = class
                .stmts
                .iter()
                .flatten()
                .enumerate()
                .filter_map(|(index, statement)| {
                    plan(class, statement, &codeception).map(|(tags, texts)| (index, tags, texts))
                })
                .collect();
            let Some(statements) = class.stmts.as_mut() else {
                return;
            };
            for (index, mut doc_tags, texts) in plans {
                let Some(groups) = parse_attributes(arena, &texts) else {
                    continue;
                };
                let Some(method) = statements.get_mut(index) else {
                    continue;
                };
                doc_tags.write(arena, method);
                append_unique_attributes(arena, method, groups);
                changed = true;
            }
        });
        changed
    }
}

/// The docblock of a method with its convertible `@depends` tags picked for
/// removal, and the attributes taking their place.
fn plan(
    class: &StmtClass<'_>,
    statement: &Node<'_>,
    codeception: &dyn Fn() -> bool,
) -> Option<(DocTags, std::vec::Vec<String>)> {
    let Node::StmtClassMethod(method) = statement else {
        return None;
    };
    let mut doc_tags = DocTags::read(statement)?;
    let current_name = identifier_name(method.name.as_ref()).unwrap_or_default();
    let mut texts = std::vec::Vec::new();
    let tags: std::vec::Vec<_> = doc_tags.named("depends").into_iter().cloned().collect();
    for tag in tags {
        let Some(text) = one_line_value(&tag).and_then(|value| {
            if codeception() {
                codeception_depends_attribute(class, current_name, value)
            } else {
                depends_attribute(class, current_name, value)
            }
        }) else {
            continue;
        };
        texts.push(text);
        doc_tags.remove(&tag);
    }
    (!texts.is_empty()).then_some((doc_tags, texts))
}

fn depends_attribute(class: &StmtClass<'_>, current_name: &str, value: &str) -> Option<String> {
    if is_other_method(class, current_name, value) {
        return Some(attribute("Depends", &[attribute_value(value)]));
    }
    if let Some(class_name) = value.strip_suffix("::class") {
        let class_constant = format!("{}::class", fully_qualified(class_name));
        return Some(attribute("DependsOnClass", &[attribute_value(&class_constant)]));
    }
    if let Some(cloned) = value.strip_prefix("clone ") {
        if !is_other_method(class, current_name, cloned) {
            return None;
        }
        return Some(attribute("DependsUsingDeepClone", &[attribute_value(cloned)]));
    }
    let (class_name, method_name) = value.split_once("::")?;
    if class_name.is_empty() || method_name.is_empty() || method_name == "class" {
        return None;
    }
    let class_constant = format!("{}::class", fully_qualified(class_name));
    Some(attribute(
        "DependsExternal",
        &[attribute_value(&class_constant), attribute_value(method_name)],
    ))
}

/// Codeception resolves a same-class method by name; other forms keep their tag.
fn codeception_depends_attribute(class: &StmtClass<'_>, current_name: &str, value: &str) -> Option<String> {
    is_other_method(class, current_name, value)
        .then(|| format!("\\{CODECEPTION_ATTRIBUTES_NAMESPACE}Depends({})", quoted_string(value)))
}

/// Whether the class declares the method under the name, other than the one
/// carrying the tag.
fn is_other_method(class: &StmtClass<'_>, current_name: &str, name: &str) -> bool {
    name != current_name && localcallee::method(class, name).is_some()
}

fn fully_qualified(class_name: &str) -> String {
    if class_name.contains('\\') && !class_name.starts_with('\\') {
        format!("\\{class_name}")
    } else {
        class_name.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::DependsAnnotationToAttribute;
    use rustor_base::testing::assert_rule;

    #[test]
    fn applies() {
        let cases = [
            (
                r#"<?php

use Rector\PHPUnit\Tests\AnnotationsToAttributes\Rector\ClassMethod\DependsAnnotationWithValueToAttributeRector\Source\AnotherTest;

class DependsExternal extends \PHPUnit\Framework\TestCase
{
    /**
     * @depends AnotherTest::testMethod
     */
    public function test(): void
    {
    }
}"#,
                r#"<?php

use Rector\PHPUnit\Tests\AnnotationsToAttributes\Rector\ClassMethod\DependsAnnotationWithValueToAttributeRector\Source\AnotherTest;

class DependsExternal extends \PHPUnit\Framework\TestCase
{
    #[\PHPUnit\Framework\Attributes\DependsExternal(AnotherTest::class, 'testMethod')]
    public function test(): void
    {
    }
}"#,
            ),
            (
                r#"<?php

use Rector\PHPUnit\Tests\AnnotationsToAttributes\Rector\ClassMethod\DependsAnnotationWithValueToAttributeRector\Source\AnotherTest;

class DependsOnClass extends \PHPUnit\Framework\TestCase
{
    /**
     * @depends AnotherTest::class
     */
    public function test(): void
    {
    }
}"#,
                r#"<?php

use Rector\PHPUnit\Tests\AnnotationsToAttributes\Rector\ClassMethod\DependsAnnotationWithValueToAttributeRector\Source\AnotherTest;

class DependsOnClass extends \PHPUnit\Framework\TestCase
{
    #[\PHPUnit\Framework\Attributes\DependsOnClass(AnotherTest::class)]
    public function test(): void
    {
    }
}"#,
            ),
            (
                r#"<?php

class DependsOnClone extends \PHPUnit\Framework\TestCase
{
    public function testOne() {}
    /**
     * @depends clone testOne
     */
    public function testTwo(): void
    {
    }
}"#,
                r#"<?php

class DependsOnClone extends \PHPUnit\Framework\TestCase
{
    public function testOne() {}
    #[\PHPUnit\Framework\Attributes\DependsUsingDeepClone('testOne')]
    public function testTwo(): void
    {
    }
}"#,
            ),
            (
                r#"<?php

class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function testOne() {}
    public function testTwo() {}
    /**
     * @depends testOne
     * @depends testTwo
     */
    public function testThree(): void
    {
    }
}"#,
                r#"<?php

class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function testOne() {}
    public function testTwo() {}
    #[\PHPUnit\Framework\Attributes\Depends('testOne')]
    #[\PHPUnit\Framework\Attributes\Depends('testTwo')]
    public function testThree(): void
    {
    }
}"#,
            ),
            (
                r#"<?php

class SkipNoAnnotation extends \PHPUnit\Framework\TestCase
{
    public function testOne(): void
    {
    }
}"#,
                r#"<?php

class SkipNoAnnotation extends \PHPUnit\Framework\TestCase
{
    public function testOne(): void
    {
    }
}"#,
            ),
            (
                r#"<?php

/**
 * Just random class, not a test class, skip it
 */
class SkipNotTestClass
{
    public function testOne() {}
    /**
     * @depends testOne
     */
    public function testThree(): void
    {
    }
}"#,
                r#"<?php

/**
 * Just random class, not a test class, skip it
 */
class SkipNotTestClass
{
    public function testOne() {}
    /**
     * @depends testOne
     */
    public function testThree(): void
    {
    }
}"#,
            ),
            (
                r#"<?php

namespace App\Tests;

final class DependsQualified extends \PHPUnit\Framework\TestCase
{
    /**
     * @depends Other\AnotherTest::testMethod
     */
    public function test(): void
    {
    }
}"#,
                r#"<?php

namespace App\Tests;

final class DependsQualified extends \PHPUnit\Framework\TestCase
{
    #[\PHPUnit\Framework\Attributes\DependsExternal(\Other\AnotherTest::class, 'testMethod')]
    public function test(): void
    {
    }
}"#,
            ),
            (
                r#"<?php

final class DependsMissing extends \PHPUnit\Framework\TestCase
{
    /**
     * @depends testMissing
     */
    public function test(): void
    {
    }
}"#,
                r#"<?php

final class DependsMissing extends \PHPUnit\Framework\TestCase
{
    /**
     * @depends testMissing
     */
    public function test(): void
    {
    }
}"#,
            ),
        ];
        for (source, expected) in cases {
            assert_rule(&DependsAnnotationToAttribute::new(None), source, expected);
        }
    }

    #[test]
    fn codeception_test() {
        let source = r#"<?php

use craft\test\TestCase;

class QueueTest extends TestCase
{
    public function testPush(): int
    {
        return 1;
    }

    /**
     * @depends testPush
     * @depends OtherTest::testRun
     */
    public function testPop(int $id): void
    {
    }
}"#;
        let expected = r#"<?php

use craft\test\TestCase;

class QueueTest extends TestCase
{
    public function testPush(): int
    {
        return 1;
    }

    /**
     * @depends OtherTest::testRun
     */
    #[\Codeception\Attribute\Depends('testPush')]
    public function testPop(int $id): void
    {
    }
}"#;
        assert_rule(&DependsAnnotationToAttribute::new(None).codeception(), source, expected);
    }

    #[test]
    fn existing_attribute() {
        assert_rule(
            &DependsAnnotationToAttribute::new(None),
            r#"<?php

namespace Rector\PHPUnit\Tests\AnnotationsToAttributes\Rector\ClassMethod\DependsAnnotationWithValueToAttributeRector\Fixture;

use PHPUnit\Framework\Attributes\Depends;
use PHPUnit\Framework\TestCase;

final class ExistingAttribute extends TestCase
{
    public function testOne()
    {
    }

    public function testTwo()
    {
    }

    /**
     * @depends testOne
     * @depends testTwo
     */
    #[Depends('testOne')]
    public function test()
    {
    }
}"#,
            r#"<?php

namespace Rector\PHPUnit\Tests\AnnotationsToAttributes\Rector\ClassMethod\DependsAnnotationWithValueToAttributeRector\Fixture;

use PHPUnit\Framework\Attributes\Depends;
use PHPUnit\Framework\TestCase;

final class ExistingAttribute extends TestCase
{
    public function testOne()
    {
    }

    public function testTwo()
    {
    }

    #[Depends('testOne')]
    #[\PHPUnit\Framework\Attributes\Depends('testTwo')]
    public function test()
    {
    }
}"#,
        );
    }
}
