//! Turns the `@dataProvider` docblock tag of a PHPUnit test method into a
//! `#[DataProvider]` attribute, or a `#[DataProviderExternal]` one for
//! `Foo::method`. Requires PHP 8.1+, as PHPUnit 10 does.
//!
//! When Codeception runs the tests, it gets `#[Codeception\Attribute\DataProvider]`
//! instead, as Codeception's loader ignores the PHPUnit attribute.

use std::cell::OnceCell;
use std::collections::HashSet;

use php_parser::ast::{Arena, Node};
use php_parser::version::Version;

use crate::rector::{FileContext, Rule};
use crate::rule::internal::doctrineannotation::Tag;
use crate::rule::internal::phpunit::{
    CODECEPTION_ATTRIBUTES_NAMESPACE, DocTags, append_attributes, attribute, attribute_texts, each_test_method_mut,
    first_word, parse_attributes, quoted_string, runs_codeception,
};

/// Moves data provider tags onto attributes.
pub struct DataProviderAnnotationToAttribute {
    pub php_version: Option<Version>,
    /// Emits the Codeception attribute whatever the project, else the project of the file decides.
    pub codeception: bool,
}

impl Rule for DataProviderAnnotationToAttribute {
    fn name(&self) -> &'static str {
        "data-provider-annotation-to-attribute"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 1)))
        {
            return;
        }
        let arena = context.arena;
        let codeception = OnceCell::new();
        let codeception =
            || *codeception.get_or_init(|| self.codeception || context.path.is_some_and(runs_codeception));
        each_test_method_mut(root, &mut |method| refactor(arena, method, &codeception));
    }
}

fn refactor<'a>(arena: &'a Arena, method: &mut Node<'a>, codeception: &dyn Fn() -> bool) {
    let Some(mut doc_tags) = DocTags::read(method) else {
        return;
    };
    let tags: std::vec::Vec<Tag> = doc_tags.named("dataProvider").into_iter().cloned().collect();
    if tags.is_empty() {
        return;
    }
    let Node::StmtClassMethod(typed) = &*method else {
        return;
    };
    let mut existing: HashSet<String> = attribute_texts(typed.attr_groups.as_deref().unwrap_or_default())
        .iter()
        .map(|text| normalized(text))
        .collect();
    let mut texts = std::vec::Vec::new();
    for tag in &tags {
        let Some(value) = first_word(tag) else {
            return;
        };
        let text = if codeception() {
            codeception_provider_attribute(value)
        } else {
            provider_attribute(value)
        };
        doc_tags.remove(tag);
        if existing.insert(normalized(&text)) {
            texts.push(text);
        }
    }
    let Some(groups) = parse_attributes(arena, &texts) else {
        return;
    };
    doc_tags.write(arena, method);
    append_attributes(arena, method, groups);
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

/// Codeception reads `Foo::method` from its single attribute, the class taken as written.
fn codeception_provider_attribute(value: &str) -> String {
    let method_name = value.trim_matches(['(', ')']);
    format!(
        "\\{CODECEPTION_ATTRIBUTES_NAMESPACE}DataProvider({})",
        quoted_string(method_name)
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
        crate::testing::assert_rule(
            &DataProviderAnnotationToAttribute {
                php_version: None,
                codeception: false,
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
    fn codeception_test() {
        crate::testing::assert_rule(
            &DataProviderAnnotationToAttribute {
                php_version: None,
                codeception: true,
            },
            r#"<?php

namespace crafttests\unit\helpers;

use craft\test\TestCase;

class ArrayHelperTest extends TestCase
{
    /**
     * @dataProvider toArrayDataProvider
     * @dataProvider \crafttests\unit\helpers\ExternalProvider::moreData
     */
    public function testToArray(array $expected, mixed $object): void
    {
        self::assertSame($expected, $object);
    }

    public static function toArrayDataProvider(): array
    {
        return [[[], []]];
    }
}"#,
            r#"<?php

namespace crafttests\unit\helpers;

use craft\test\TestCase;

class ArrayHelperTest extends TestCase
{
    #[\Codeception\Attribute\DataProvider('toArrayDataProvider')]
    #[\Codeception\Attribute\DataProvider('\crafttests\unit\helpers\ExternalProvider::moreData')]
    public function testToArray(array $expected, mixed $object): void
    {
        self::assertSame($expected, $object);
    }

    public static function toArrayDataProvider(): array
    {
        return [[[], []]];
    }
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
}
