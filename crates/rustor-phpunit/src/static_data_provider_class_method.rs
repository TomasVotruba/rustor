//! Makes data providers static, as PHPUnit 10 expects - port of Rector's StaticDataProviderClassMethodRector.
//!
//! In a test case, a method that a test of the class or of a parent class names through `@dataProvider` or
//! `#[DataProvider]` becomes static, unless it is static already or its body reads `$this`.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Node, StmtClass, StmtClassMethod};
use php_parser::visitor::nsresolver::attributes_resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classmember::{self, rewrite_modifiers};
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier_name, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::phpunit::{DataProviderCollector, TestClasses, data_provider_names};

/// Codeception's unit test base class, lowercased as the collector keeps it.
const CODECEPTION_UNIT: &str = "codeception\\test\\unit";

/// Rewrites `public function provideData()`, named by a test of the class or of a parent class below TestCase, to
/// `public static function provideData()`.
#[derive(Default)]
pub struct StaticDataProviderClassMethod {
    providers: Option<Arc<DataProviderCollector>>,
    class_registry: Option<Arc<Registry>>,
}

impl StaticDataProviderClassMethod {
    pub fn new() -> Self {
        Self::default()
    }

    /// Proves test cases through parents declared in other files, and reads the data providers their tests name.
    pub fn with_providers(providers: Arc<DataProviderCollector>) -> Self {
        StaticDataProviderClassMethod {
            providers: Some(providers),
            class_registry: None,
        }
    }

    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for StaticDataProviderClassMethod {
    fn name(&self) -> &'static str {
        "static-data-provider-class-method"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let local;
        let collector = match &self.providers {
            Some(providers) => providers.as_ref(),
            None => {
                let mut file_collector = DataProviderCollector::new();
                file_collector.collect(root);
                local = file_collector;
                &local
            }
        };
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let providers = static_providers(root, collector, &test_classes);
        if providers.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            if let Node::StmtClassMethod(method) = node
                && providers.contains(&(&**method as *const StmtClassMethod<'_> as usize))
            {
                rewrite_modifiers(context.arena, method, |modifiers| {
                    modifiers.insert("static".to_string());
                });
            }
            true
        });
        true
    }
}

/// The addresses of the data providers to make static.
fn static_providers(root: &Node<'_>, collector: &DataProviderCollector, test_classes: &TestClasses) -> HashSet<usize> {
    let mut providers = HashSet::new();
    inspect(root, &mut |node| {
        let Node::StmtClass(class) = node else {
            return true;
        };
        let class_name = attributes_resolved_name(&class.attributes).filter(|_| class.name.is_some());
        if !is_test_class(class, class_name, collector, test_classes) {
            return true;
        }
        let mut names = data_provider_names(class);
        if let Some(class_name) = class_name {
            names.extend(collector.inherited_provider_names(class_name).unwrap_or_default());
        }
        for method in classmember::methods(class) {
            let named = identifier_name(method.name.as_ref()).is_some_and(|name| names.contains(&name.to_lowercase()));
            if named && !has_modifier(method, "static") && !reads_this(method) {
                providers.insert(method as *const StmtClassMethod<'_> as usize);
            }
        }
        true
    });
    providers
}

/// Whether the class extends PHPUnit's TestCase: its parent, or a parent the collector knows, is a `*TestCase` or
/// Codeception's `Unit`, which extends TestCase.
fn is_test_class(
    class: &StmtClass<'_>,
    class_name: Option<&str>,
    collector: &DataProviderCollector,
    test_classes: &TestClasses,
) -> bool {
    test_classes.is_test_case(class)
        || class_name.is_some_and(|class_name| {
            collector.ancestors(class_name).iter().any(|ancestor| {
                ancestor == CODECEPTION_UNIT || ancestor.rsplit('\\').next().unwrap_or_default().ends_with("testcase")
            })
        })
}

/// Whether the body reads `$this`, nested closures and classes included.
fn reads_this(method: &StmtClassMethod<'_>) -> bool {
    let Some(body) = &method.stmt else {
        return false;
    };
    let mut found = false;
    inspect(body, &mut |node| {
        if let Node::ExprVariable(variable) = node
            && matches!(&variable.name, Some(Node::Identifier(name)) if text(name.value) == "$this")
        {
            found = true;
        }
        !found
    });
    found
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::StaticDataProviderClassMethod;
    use rustor_base::rule::internal::phpunit::DataProviderCollector;
    use rustor_base::testing::{assert_rule, with_root};

    /// The rule with the data of other files of the project collected.
    fn with_sources(sources: &[&str]) -> StaticDataProviderClassMethod {
        let mut collector = DataProviderCollector::new();
        for source in sources {
            with_root(source, |_, root| collector.collect(root));
        }
        StaticDataProviderClassMethod::with_providers(Arc::new(collector))
    }

    fn check(source: &str, expected: &str) {
        assert_rule(&with_sources(&[source]), source, expected);
    }

    #[test]
    fn some_class() {
        check(
            r"<?php

namespace Rector\PHPUnit\Tests\PHPUnit100\Rector\Class_\StaticDataProviderClassMethodRector\Fixture;

use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    /**
     * @dataProvider provideData()
     */
    public function test()
    {
    }

    public function provideData()
    {
        yield [1];
    }
}

?>
",
            r"<?php

namespace Rector\PHPUnit\Tests\PHPUnit100\Rector\Class_\StaticDataProviderClassMethodRector\Fixture;

use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    /**
     * @dataProvider provideData()
     */
    public function test()
    {
    }

    public static function provideData()
    {
        yield [1];
    }
}

?>
",
        );
    }

    #[test]
    fn cover_no_bracket_name() {
        check(
            r"<?php

namespace Rector\PHPUnit\Tests\PHPUnit100\Rector\Class_\StaticDataProviderClassMethodRector\Fixture;

use PHPUnit\Framework\TestCase;

final class CoverNoBracketName extends TestCase
{
    /**
     * @dataProvider provideData
     */
    public function test()
    {
    }

    public function provideData()
    {
        yield [1];
    }
}

?>
",
            r"<?php

namespace Rector\PHPUnit\Tests\PHPUnit100\Rector\Class_\StaticDataProviderClassMethodRector\Fixture;

use PHPUnit\Framework\TestCase;

final class CoverNoBracketName extends TestCase
{
    /**
     * @dataProvider provideData
     */
    public function test()
    {
    }

    public static function provideData()
    {
        yield [1];
    }
}

?>
",
        );
    }

    #[test]
    fn handle_abstract_data_provider() {
        check(
            r"<?php

namespace Rector\PHPUnit\Tests\PHPUnit100\Rector\Class_\StaticDataProviderClassMethodRector\Fixture;

use PHPUnit\Framework\TestCase;

abstract class HandleAbstractDataProvider extends TestCase
{
    /**
     * @dataProvider provideData
     */
    public function test()
    {
    }

    public abstract function provideData();
}

?>
",
            r"<?php

namespace Rector\PHPUnit\Tests\PHPUnit100\Rector\Class_\StaticDataProviderClassMethodRector\Fixture;

use PHPUnit\Framework\TestCase;

abstract class HandleAbstractDataProvider extends TestCase
{
    /**
     * @dataProvider provideData
     */
    public function test()
    {
    }

    abstract public static function provideData();
}

?>
",
        );
    }

    #[test]
    fn multiple_data_providers() {
        check(
            r"<?php

namespace Rector\PHPUnit\Tests\PHPUnit100\Rector\Class_\StaticDataProviderClassMethodRector\Fixture;

use PHPUnit\Framework\TestCase;

final class MultipleDataProviders extends TestCase
{
    /**
     * @dataProvider provideData
     * @dataProvider provideMoreData()
     */
    public function test()
    {
    }

    public function provideData()
    {
        yield [1];
    }

    public function provideMoreData()
    {
        yield [1];
    }
}

?>
",
            r"<?php

namespace Rector\PHPUnit\Tests\PHPUnit100\Rector\Class_\StaticDataProviderClassMethodRector\Fixture;

use PHPUnit\Framework\TestCase;

final class MultipleDataProviders extends TestCase
{
    /**
     * @dataProvider provideData
     * @dataProvider provideMoreData()
     */
    public function test()
    {
    }

    public static function provideData()
    {
        yield [1];
    }

    public static function provideMoreData()
    {
        yield [1];
    }
}

?>
",
        );
    }

    const ANOTHER_ABSTRACT_CLASS: &str = r"<?php

namespace Rector\PHPUnit\Tests\PHPUnit100\Rector\Class_\StaticDataProviderClassMethodRector\Source;

use PHPUnit\Framework\TestCase;

abstract class AnotherAbstractClass extends TestCase
{
    /**
     * @dataProvider dataProvider
     */
    public function testWithDataProvider($value1, $value2): void
    {

    }

    abstract public function dataProvider(): array;
}
";

    #[test]
    fn respect_parent_abstract_class() {
        let source = r"<?php

namespace Rector\PHPUnit\Tests\PHPUnit100\Rector\Class_\StaticDataProviderClassMethodRector\Fixture;

use Rector\PHPUnit\Tests\PHPUnit100\Rector\Class_\StaticDataProviderClassMethodRector\Source\AnotherAbstractClass;

final class RespectParentAbstractClass extends AnotherAbstractClass
{
    public function dataProvider(): array
    {
        return [
            [1, 2],
        ];
    }
}

?>
";
        let expected = source.replace("public function dataProvider", "public static function dataProvider");
        assert_rule(&with_sources(&[ANOTHER_ABSTRACT_CLASS, source]), source, &expected);
    }

    const ABSTRACT_CLASS_WITH_DATA_PROVIDER: &str = r"<?php

namespace Rector\PHPUnit\Tests\PHPUnit100\Rector\Class_\StaticDataProviderClassMethodRector\Source;

use PHPUnit\Framework\TestCase;

abstract class AbstractClassWithDataProvider extends TestCase
{
    /**
     * @dataProvider provideData
     */
    public function test(): void
    {

    }

    abstract public function provideData(): array;
}
";

    #[test]
    fn respect_parent_data_provider() {
        let source = r"<?php

namespace Rector\PHPUnit\Tests\PHPUnit100\Rector\Class_\StaticDataProviderClassMethodRector\Fixture;

use Rector\PHPUnit\Tests\PHPUnit100\Rector\Class_\StaticDataProviderClassMethodRector\Source\AbstractClassWithDataProvider;

final class RespectParentDataProvider extends AbstractClassWithDataProvider
{
    public function provideData(): array
    {
        return [[1, 2]];
    }
}

?>
";
        let expected = source.replace("public function provideData", "public static function provideData");
        assert_rule(
            &with_sources(&[ABSTRACT_CLASS_WITH_DATA_PROVIDER, source]),
            source,
            &expected,
        );
    }

    #[test]
    fn makes_the_abstract_parent_providers_static() {
        let expected = ABSTRACT_CLASS_WITH_DATA_PROVIDER.replace(
            "abstract public function provideData",
            "abstract public static function provideData",
        );
        check(ABSTRACT_CLASS_WITH_DATA_PROVIDER, &expected);
    }

    #[test]
    fn skip_already_static() {
        let source = r"<?php

namespace Rector\PHPUnit\Tests\PHPUnit100\Rector\Class_\StaticDataProviderClassMethodRector\Fixture;

use PHPUnit\Framework\TestCase;

final class SkipAlreadyStatic extends TestCase
{
    /**
     * @dataProvider provideData()
     */
    public function test()
    {
    }

    public static function provideData()
    {
        yield [1];
    }
}
";
        check(source, source);
    }

    #[test]
    fn skip_containing_this() {
        let source = r"<?php

namespace Rector\PHPUnit\Tests\PHPUnit100\Rector\Class_\StaticDataProviderClassMethodRector\Fixture;

use PHPUnit\Framework\TestCase;
use Rector\PHPUnit\Tests\PHPUnit100\Rector\Class_\StaticDataProviderClassMethodRector\Source\SomeClassToMock;

final class SkipContainingThis extends TestCase
{
    /**
     * @dataProvider provideData()
     */
    public function test()
    {
    }

    public function provideData()
    {
        $mock = $this->createMock(SomeClassToMock::class);

        yield 'thing generated' => [$mock];
    }
}
";
        check(source, source);
    }

    #[test]
    fn makes_providers_of_a_test_case_declared_in_another_file_static() {
        let base = r"<?php
namespace App\Tests;
abstract class WallabagTestCase extends \Symfony\Bundle\FrameworkBundle\Test\WebTestCase
{
}
";
        let grand_base = r"<?php
namespace App\Tests;
abstract class ApiTestBase extends WallabagTestCase
{
}
";
        let source = r"<?php
namespace App\Tests\Api;
use App\Tests\ApiTestBase;
class EntryControllerTest extends ApiTestBase
{
    #[\PHPUnit\Framework\Attributes\DataProvider('provideUrls')]
    public function testUrl(string $url)
    {
    }
    public function provideUrls(): array
    {
        return [['a'], [fn () => self::fail('never')]];
    }
}
";
        let expected = source.replace("public function provideUrls", "public static function provideUrls");
        assert_rule(&with_sources(&[base, grand_base, source]), source, &expected);
        assert_rule(&with_sources(&[source]), source, source);
    }

    #[test]
    fn makes_a_provider_calling_self_or_parent_static() {
        let source = r"<?php
use PHPUnit\Framework\TestCase;
class JavaScriptOnlyLinkTest extends TestCase implements \Countable
{
    /**
     * @dataProvider anchors
     */
    public function testAnchor($anchor)
    {
    }
    public function anchors(): iterable
    {
        self::fail('not yet');
        yield parent::class => [self::helper()];
    }
    public function helper()
    {
    }
}
class ChildTest extends JavaScriptOnlyLinkTest
{
}
";
        let expected = source.replace("public function anchors", "public static function anchors");
        check(source, &expected);
    }

    #[test]
    fn skips_this_in_a_nested_closure_and_non_tests() {
        let source = r"<?php
use PHPUnit\Framework\TestCase;
final class SomeTest extends TestCase
{
    /**
     * @dataProvider provideData
     */
    public function test()
    {
    }
    public function provideData()
    {
        yield [function () { return $this->value; }];
    }
}
final class NotATest
{
    /**
     * @dataProvider provideData
     */
    public function test()
    {
    }
    public function provideData()
    {
        yield [1];
    }
}
";
        check(source, source);
    }

    #[test]
    fn codeception_unit() {
        check(
            r"<?php

namespace crafttests\unit\helpers;

use Codeception\Test\Unit;

class ImageTransformsTest extends Unit
{
    /**
     * @dataProvider createTransformsFromStringProvider
     */
    public function testCreateTransformsFromString(): void
    {
    }

    public function createTransformsFromStringProvider(): array
    {
        return [];
    }

    /**
     * @dataProvider normalizeTransformProvider
     */
    public function testNormalizeTransform(): void
    {
    }

    public function normalizeTransformProvider(): array
    {
        return [$this->make()];
    }
}
",
            r"<?php

namespace crafttests\unit\helpers;

use Codeception\Test\Unit;

class ImageTransformsTest extends Unit
{
    /**
     * @dataProvider createTransformsFromStringProvider
     */
    public function testCreateTransformsFromString(): void
    {
    }

    public static function createTransformsFromStringProvider(): array
    {
        return [];
    }

    /**
     * @dataProvider normalizeTransformProvider
     */
    public function testNormalizeTransform(): void
    {
    }

    public function normalizeTransformProvider(): array
    {
        return [$this->make()];
    }
}
",
        );
    }
}
