//! Makes data providers public, as PHPUnit 10 requires.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Node, StmtClass, StmtClassMethod};
use php_parser::visitor::classresolver::Registry;
use php_parser::visitor::nsresolver::attributes_resolved_name;

use rustor_base::classresolver::Registry as ProjectRegistry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classmember::{methods, rewrite_modifiers};
use rustor_base::rule::internal::classscope::has_final_modifier;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::phpunit::{DataProviderCollector, TestClasses, data_provider_methods};

/// Rewrites `protected function provideData()`, named by a test of the same
/// class through `@dataProvider` or `#[DataProvider]`, to `public function
/// provideData()`. A provider a test of an ancestor names counts too.
///
/// A subclass redeclaring the provider protected would no longer compile, so a
/// class that is not final changes only when the file proves no subclass
/// declares the method.
#[derive(Default)]
pub struct PublicDataProviderClassMethod {
    providers: Option<Arc<DataProviderCollector>>,
    class_registry: Option<Arc<ProjectRegistry>>,
}

impl PublicDataProviderClassMethod {
    pub fn new() -> Self {
        Self::default()
    }

    /// Also reads the providers the tests of ancestors in other files name.
    pub fn with_providers(providers: Arc<DataProviderCollector>) -> Self {
        PublicDataProviderClassMethod {
            providers: Some(providers),
            class_registry: None,
        }
    }

    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<ProjectRegistry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for PublicDataProviderClassMethod {
    fn name(&self) -> &'static str {
        "public-data-provider-class-method"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let mut picked = HashSet::new();
        {
            let mut registry = Registry::new();
            registry.collect_with_resolved_names(root);
            inspect(root, &mut |node| {
                let Node::StmtClass(class) = node else {
                    return true;
                };
                for method in self.provider_methods(class, &test_classes) {
                    if !is_public(method) && no_subclass_declares(class, method, &registry) {
                        picked.insert(method as *const StmtClassMethod<'_> as usize);
                    }
                }
                true
            });
        }
        if picked.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            if let Node::StmtClassMethod(method) = node
                && picked.contains(&(&**method as *const StmtClassMethod<'_> as usize))
            {
                rewrite_modifiers(context.arena, method, |modifiers| {
                    modifiers.remove("private");
                    modifiers.remove("protected");
                    modifiers.insert("public".to_string());
                });
            }
            true
        });
        true
    }
}

impl PublicDataProviderClassMethod {
    /// The class's methods that its own tests, in a test case, or the tests of
    /// its ancestors name as data providers.
    fn provider_methods<'t, 'a>(
        &self,
        class: &'t StmtClass<'a>,
        test_classes: &TestClasses,
    ) -> std::vec::Vec<&'t StmtClassMethod<'a>> {
        let mut provider_methods = if test_classes.is_test_case(class) {
            data_provider_methods(class)
        } else {
            std::vec::Vec::new()
        };
        let Some(class_name) = attributes_resolved_name(&class.attributes) else {
            return provider_methods;
        };
        let Some(providers) = self.providers.as_ref().filter(|_| class.extends.is_some()) else {
            return provider_methods;
        };
        let Some(inherited) = providers.inherited_provider_names(class_name) else {
            return provider_methods;
        };
        for method in methods(class) {
            let named =
                identifier_name(method.name.as_ref()).is_some_and(|name| inherited.contains(&name.to_lowercase()));
            if named && !provider_methods.iter().any(|known| std::ptr::eq(*known, method)) {
                provider_methods.push(method);
            }
        }
        provider_methods
    }
}

fn is_public(method: &StmtClassMethod<'_>) -> bool {
    !method.modifiers.iter().flatten().any(|modifier| {
        matches!(modifier, Node::Identifier(identifier)
            if ["private", "protected"].iter().any(|hidden| text(identifier.value).eq_ignore_ascii_case(hidden)))
    })
}

fn no_subclass_declares(class: &StmtClass<'_>, method: &StmtClassMethod<'_>, registry: &Registry<'_, '_>) -> bool {
    if has_final_modifier(class) {
        return true;
    }
    let Some(class_name) = attributes_resolved_name(&class.attributes) else {
        return false;
    };
    let Some(Node::Identifier(method_name)) = &method.name else {
        return false;
    };
    let (declared, resolvable) = registry.descendant_declares_method(
        class_name.strip_prefix('\\').unwrap_or(class_name),
        text(method_name.value),
    );
    resolvable && !declared
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::PublicDataProviderClassMethod;
    use rustor_base::rule::internal::phpunit::DataProviderCollector;
    use rustor_base::testing::{assert_rule, with_root};

    #[test]
    fn applies() {
        let cases = [
            (
                r#"<?php
use PHPUnit\Framework\TestCase;
use PHPUnit\Framework\Attributes\DataProvider;
final class SomeTest extends TestCase
{
    /**
     * @dataProvider provideData()
     * @dataProvider provideMoreData
     */
    public function test()
    {
    }
    #[DataProvider('provideOtherData')]
    public function testOther()
    {
    }
    protected function provideData()
    {
        yield [1];
    }
    /**
     * More data.
     */
    private static function provideMoreData()
    {
        yield [1];
    }
    protected function provideOtherData()
    {
        yield [1];
    }
}"#,
                r#"<?php
use PHPUnit\Framework\TestCase;
use PHPUnit\Framework\Attributes\DataProvider;
final class SomeTest extends TestCase
{
    /**
     * @dataProvider provideData()
     * @dataProvider provideMoreData
     */
    public function test()
    {
    }
    #[DataProvider('provideOtherData')]
    public function testOther()
    {
    }
    public function provideData()
    {
        yield [1];
    }
    /**
     * More data.
     */
    public static function provideMoreData()
    {
        yield [1];
    }
    public function provideOtherData()
    {
        yield [1];
    }
}"#,
            ),
            (
                r#"<?php
use PHPUnit\Framework\TestCase;
abstract class SomeTestCase extends TestCase
{
    /**
     * @dataProvider provideData
     */
    public function test()
    {
    }
    protected abstract function provideData();
}"#,
                r#"<?php
use PHPUnit\Framework\TestCase;
abstract class SomeTestCase extends TestCase
{
    /**
     * @dataProvider provideData
     */
    public function test()
    {
    }
    abstract public function provideData();
}"#,
            ),
            (
                r#"<?php
use PHPUnit\Framework\TestCase;
abstract class SomeTestCase extends TestCase
{
    /**
     * @dataProvider provideData
     */
    public function test()
    {
    }
    protected function provideData()
    {
        yield [1];
    }
}
final class ChildTest extends SomeTestCase
{
    protected function provideData()
    {
        yield [2];
    }
}"#,
                r#"<?php
use PHPUnit\Framework\TestCase;
abstract class SomeTestCase extends TestCase
{
    /**
     * @dataProvider provideData
     */
    public function test()
    {
    }
    protected function provideData()
    {
        yield [1];
    }
}
final class ChildTest extends SomeTestCase
{
    protected function provideData()
    {
        yield [2];
    }
}"#,
            ),
            (
                r#"<?php
use PHPUnit\Framework\TestCase;
final class SomeTest extends TestCase
{
    public function test()
    {
    }
    protected function provideData()
    {
        yield [1];
    }
}"#,
                r#"<?php
use PHPUnit\Framework\TestCase;
final class SomeTest extends TestCase
{
    public function test()
    {
    }
    protected function provideData()
    {
        yield [1];
    }
}"#,
            ),
        ];
        for (source, expected) in cases {
            assert_rule(&PublicDataProviderClassMethod::new(), source, expected);
        }
    }

    #[test]
    fn applies_with_providers() {
        let parent_source = r#"<?php
namespace App;
abstract class AbstractTest extends \PHPUnit\Framework\TestCase
{
    /**
     * @dataProvider provideData
     */
    public function test($value): void
    {
    }

    abstract protected function provideData(): array;
}"#;
        let source = r#"<?php
use App\AbstractTest;
final class SomeTest extends AbstractTest
{
    protected function provideData(): array
    {
        return [[1]];
    }

    protected function helper(): array
    {
        return [];
    }
}"#;
        let expected = r#"<?php
use App\AbstractTest;
final class SomeTest extends AbstractTest
{
    public function provideData(): array
    {
        return [[1]];
    }

    protected function helper(): array
    {
        return [];
    }
}"#;
        let mut providers = DataProviderCollector::new();
        for code in [parent_source, source] {
            with_root(code, |_, root| providers.collect(root));
        }
        assert_rule(
            &PublicDataProviderClassMethod::with_providers(Arc::new(providers)),
            source,
            expected,
        );
    }
}
