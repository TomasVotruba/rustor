//! Turns the `@dataProvider` docblock tag of a PHPUnit test method into a
//! `#[DataProvider]` attribute, or a `#[DataProviderExternal]` one for
//! `Foo::method`. Requires PHP 8.1+, as PHPUnit 10 does. Skips Codeception
//! tests, see `data-provider-annotation-to-codeception-attribute`.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Arena, Node};
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrineannotation::Tag;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::phpunit::{
    DocTags, TestClasses, append_attributes, attribute, attribute_texts, first_word, is_codeception_test,
    parse_attributes, quoted_string,
};

/// Moves data provider tags onto attributes.
pub struct DataProviderAnnotationToAttribute {
    pub php_version: Option<Version>,
    /// The project's classes, to tell Codeception tests through their parents.
    pub class_registry: Option<Arc<Registry>>,
}

impl Rule for DataProviderAnnotationToAttribute {
    fn name(&self) -> &'static str {
        "data-provider-annotation-to-attribute"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 1)))
        {
            return false;
        }
        let mut changed = false;
        let arena = context.arena;
        let class_registry = self.class_registry.as_deref();
        let test_classes = TestClasses::with_class_registry(root, class_registry);
        inspect_mut(root, &mut |node| {
            let codeception = match &*node {
                Node::StmtClass(class) => is_codeception_test(class, class_registry),
                Node::StmtTrait(_) => false,
                _ => return true,
            };
            if !codeception {
                test_classes.each_test_method_mut(node, &mut |method| changed |= refactor(arena, method));
            }
            false
        });
        changed
    }
}

/// Whether the method changed.
fn refactor<'a>(arena: &'a Arena, method: &mut Node<'a>) -> bool {
    let Some(mut doc_tags) = DocTags::read(method) else {
        return false;
    };
    let tags: std::vec::Vec<Tag> = doc_tags.named("dataProvider").into_iter().cloned().collect();
    if tags.is_empty() {
        return false;
    }
    let Node::StmtClassMethod(typed) = &*method else {
        return false;
    };
    let mut existing: HashSet<String> = attribute_texts(typed.attr_groups.as_deref().unwrap_or_default())
        .iter()
        .map(|text| normalized(text))
        .collect();
    let mut texts = std::vec::Vec::new();
    for tag in &tags {
        let Some(value) = first_word(tag) else {
            return false;
        };
        let text = provider_attribute(value);
        doc_tags.remove(tag);
        if existing.insert(normalized(&text)) {
            texts.push(text);
        }
    }
    let Some(groups) = parse_attributes(arena, &texts) else {
        return false;
    };
    doc_tags.write(arena, method);
    append_attributes(arena, method, groups);
    true
}

fn provider_attribute(value: &str) -> String {
    let method_name = value.trim_matches(['(', ')']);
    let Some((class_name, external_method)) = method_name.split_once("::") else {
        return attribute("DataProvider", &[quoted_string(method_name)]);
    };
    let class_name = if class_name.starts_with('\\') {
        class_name.to_string()
    } else {
        format!("\\{class_name}")
    };
    attribute(
        "DataProviderExternal",
        &[format!("{class_name}::class"), quoted_string(external_method)],
    )
}

/// Reads an attribute as its short lowercased name and arguments, so
/// `#[DataProvider('a')]` under a `use` matches the fully qualified spelling.
fn normalized(text: &str) -> String {
    let (name, arguments) = text.split_once('(').unwrap_or((text, ""));
    let name = name.rsplit('\\').next().unwrap_or_default();
    format!("{}({arguments}", name.trim().to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::DataProviderAnnotationToAttribute;

    fn check(source: &str, expected: &str) {
        rustor_base::testing::assert_rule(
            &DataProviderAnnotationToAttribute {
                php_version: None,
                class_registry: None,
            },
            source,
            expected,
        );
    }

    #[test]
    fn already_in_use() {
        check(
            r#"<?php

use PHPUnit\Framework\Attributes\DataProvider;
use PHPUnit\Framework\TestCase;

final class AlreadyInUse extends TestCase
{
    /**
    * @dataProvider someMethod()
    */
    public function test(): void
    {
    }
}"#,
            r#"<?php

use PHPUnit\Framework\Attributes\DataProvider;
use PHPUnit\Framework\TestCase;

final class AlreadyInUse extends TestCase
{
    #[\PHPUnit\Framework\Attributes\DataProvider('someMethod')]
    public function test(): void
    {
    }
}"#,
        );
    }

    #[test]
    fn both_annotation_and_attribute_exists() {
        check(
            r#"<?php

declare(strict_types=1);

use PHPUnit\Framework\Attributes\DataProvider;
use PHPUnit\Framework\TestCase;

final class BothAnnotationAndAttributeExists extends TestCase
{
    /** @dataProvider provideData */
    #[DataProvider('provideData')]
    public function testExample(string $value): void
    {
        self::assertNotEmpty($value);
    }

    public static function provideData(): iterable
    {
        yield 'case 1' => ['foo'];
        yield 'case 2' => ['bar'];
    }
}"#,
            r#"<?php

declare(strict_types=1);

use PHPUnit\Framework\Attributes\DataProvider;
use PHPUnit\Framework\TestCase;

final class BothAnnotationAndAttributeExists extends TestCase
{
    #[DataProvider('provideData')]
    public function testExample(string $value): void
    {
        self::assertNotEmpty($value);
    }

    public static function provideData(): iterable
    {
        yield 'case 1' => ['foo'];
        yield 'case 2' => ['bar'];
    }
}"#,
        );
    }

    #[test]
    fn external_provider_fqcn() {
        check(
            r#"<?php

use PHPUnit\Framework\TestCase;

final class FooTest extends TestCase
{
    /**
     * @dataProvider \Tests\Foo\ExternalProvider::barProvider
     **/
    public function testBar()
    {
        self::assertTrue(true);
    }
}

final class ExternalProvider
{
    public static function barProvider()
    {}
}"#,
            r#"<?php

use PHPUnit\Framework\TestCase;

final class FooTest extends TestCase
{
    #[\PHPUnit\Framework\Attributes\DataProviderExternal(\Tests\Foo\ExternalProvider::class, 'barProvider')]
    public function testBar()
    {
        self::assertTrue(true);
    }
}

final class ExternalProvider
{
    public static function barProvider()
    {}
}"#,
        );
    }

    #[test]
    fn external_provider() {
        check(
            r#"<?php

use PHPUnit\Framework\TestCase;

final class FooTest extends TestCase
{
    /**
     * @dataProvider Tests\Foo\ExternalProvider::barProvider
     **/
    public function testBar()
    {
        self::assertTrue(true);
    }
}

final class ExternalProvider
{
    public static function barProvider()
    {}
}"#,
            r#"<?php

use PHPUnit\Framework\TestCase;

final class FooTest extends TestCase
{
    #[\PHPUnit\Framework\Attributes\DataProviderExternal(\Tests\Foo\ExternalProvider::class, 'barProvider')]
    public function testBar()
    {
        self::assertTrue(true);
    }
}

final class ExternalProvider
{
    public static function barProvider()
    {}
}"#,
        );
    }

    #[test]
    fn fixture() {
        check(
            r#"<?php

class SomeTest extends \PHPUnit\Framework\TestCase
{
    /**
     * @dataProvider someMethod()
     */
    public function test(): void
    {
    }
}"#,
            r#"<?php

class SomeTest extends \PHPUnit\Framework\TestCase
{
    #[\PHPUnit\Framework\Attributes\DataProvider('someMethod')]
    public function test(): void
    {
    }
}"#,
        );
    }

    #[test]
    fn in_test_trait() {
        check(
            r#"<?php

trait SomeTestTrait
{
    /**
     * @dataProvider someMethod()
     */
    public function test(): void
    {
    }
}"#,
            r#"<?php

trait SomeTestTrait
{
    #[\PHPUnit\Framework\Attributes\DataProvider('someMethod')]
    public function test(): void
    {
    }
}"#,
        );
    }

    #[test]
    fn skip_non_public_trait_method() {
        let source = r#"<?php

trait SkipNonPublicTraitMethod
{
    /**
     * @dataProvider someMethod()
     */
    protected function test(): void
    {
    }
}"#;
        check(source, source);
    }

    #[test]
    fn skip_static_trait_method() {
        let source = r#"<?php

trait SkipStaticTraitMethod
{
    /**
     * @dataProvider someMethod()
     */
    public static function test(): void
    {
    }
}"#;
        check(source, source);
    }

    #[test]
    fn with_comment_above() {
        check(
            r#"<?php

class WithCommentAbove extends \PHPUnit\Framework\TestCase
{
    /**
     * This is a useless test to demonstrate a problem.
     *
     * @dataProvider dataProvider
     */
    public function testProvider(bool $expected): void
    {
        self::assertSame($expected, $expected);
    }

    public static function dataProvider(): iterable
    {
        yield [true];
    }
}"#,
            r#"<?php

class WithCommentAbove extends \PHPUnit\Framework\TestCase
{
    /**
     * This is a useless test to demonstrate a problem.
     */
    #[\PHPUnit\Framework\Attributes\DataProvider('dataProvider')]
    public function testProvider(bool $expected): void
    {
        self::assertSame($expected, $expected);
    }

    public static function dataProvider(): iterable
    {
        yield [true];
    }
}"#,
        );
    }

    #[test]
    fn with_comment_below() {
        check(
            r#"<?php

class WithCommentBelow extends \PHPUnit\Framework\TestCase
{
    /**
     * @dataProvider dataProvider
     *
     * This is a useless test to demonstrate a problem.
     */
    public function testProvider(bool $expected): void
    {
        self::assertSame($expected, $expected);
    }

    public static function dataProvider(): iterable
    {
        yield [true];
    }
}"#,
            r#"<?php

class WithCommentBelow extends \PHPUnit\Framework\TestCase
{
    #[\PHPUnit\Framework\Attributes\DataProvider('dataProvider')]
    public function testProvider(bool $expected): void
    {
        self::assertSame($expected, $expected);
    }

    public static function dataProvider(): iterable
    {
        yield [true];
    }
}"#,
        );
    }

    #[test]
    fn skip_codeception_test() {
        let mut registry = rustor_base::classresolver::Registry::new();
        rustor_base::testing::with_root(
            r"<?php

namespace craft\test;

abstract class TestCase extends \Codeception\Test\Unit
{
}",
            |_, root| registry.collect(root),
        );
        let source = r"<?php

namespace crafttests\unit;

use craft\test\TestCase;

class CraftTest extends TestCase
{
    /**
     * @dataProvider createObjectDualClassProvider
     */
    public function testCreateObjectDualClass(array $config): void
    {
    }
}";
        rustor_base::testing::assert_rule(
            &DataProviderAnnotationToAttribute {
                php_version: None,
                class_registry: Some(std::sync::Arc::new(registry)),
            },
            source,
            source,
        );
    }
}
