//! Makes data providers static, as PHPUnit 10 expects.
//!
//! A static method cannot override or be overridden by an instance one, so the
//! class must extend PHPUnit's TestCase itself, implement no interface, and be
//! final or have no subclass in the file declaring the method. The body must
//! not reach the instance: no `$this`, no `parent::` call, and no `self::` or
//! `static::` call to a method of the class that is not static.

use std::collections::HashSet;

use php_parser::ast::{Node, StmtClass, StmtClassMethod};
use php_parser::visitor::classresolver::Registry;
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use crate::rector::{FileContext, Rule};
use crate::rule::internal::classmember::rewrite_modifiers;
use crate::rule::internal::classscope::has_final_modifier;
use crate::rule::internal::nodeutil::{identifier_name, text};
use crate::rule::internal::nodewalk::{inspect, inspect_mut};
use crate::rule::internal::phpunit::{call_name, data_provider_methods};

const TEST_CASE_CLASS: &str = "PHPUnit\\Framework\\TestCase";

/// Rewrites `public function provideData()`, named by a test of the same class
/// through `@dataProvider` or `#[DataProvider]`, to `public static function
/// provideData()`.
pub struct StaticDataProviderClassMethod;

impl Rule for StaticDataProviderClassMethod {
    fn name(&self) -> &'static str {
        "static-data-provider-class-method"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) {
        let providers = static_providers(root);
        if providers.is_empty() {
            return;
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
    }
}

/// The addresses of the data providers that can become static.
fn static_providers(root: &Node<'_>) -> HashSet<usize> {
    let mut registry = Registry::new();
    registry.collect_with_resolved_names(root);
    let mut providers = HashSet::new();
    inspect(root, &mut |node| {
        let Node::StmtClass(class) = node else {
            return true;
        };
        if class
            .implements
            .as_ref()
            .is_some_and(|implements| !implements.is_empty())
        {
            return true;
        }
        let parent = class.extends.as_ref().and_then(resolved_name).unwrap_or_default();
        if !parent
            .strip_prefix('\\')
            .unwrap_or(parent)
            .eq_ignore_ascii_case(TEST_CASE_CLASS)
        {
            return true;
        }
        let mut static_methods = static_method_names(class);
        for method in data_provider_methods(class) {
            let Some(name) = identifier_name(method.name.as_ref()) else {
                continue;
            };
            let lowered = name.to_lowercase();
            if static_methods.contains(&lowered)
                || reaches_instance(method, &static_methods)
                || !no_subclass_declares(class, name, &registry)
            {
                continue;
            }
            providers.insert(method as *const StmtClassMethod<'_> as usize);
            static_methods.insert(lowered);
        }
        true
    });
    providers
}

fn static_method_names(class: &StmtClass<'_>) -> HashSet<String> {
    let mut names = HashSet::new();
    for statement in class.stmts.iter().flatten() {
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        let Some(name) = identifier_name(method.name.as_ref()) else {
            continue;
        };
        let is_static = method.modifiers.iter().flatten().any(|modifier| {
            matches!(modifier, Node::Identifier(keyword) if text(keyword.value).eq_ignore_ascii_case("static"))
        });
        if is_static {
            names.insert(name.to_lowercase());
        }
    }
    names
}

/// Whether the body needs an object: it reads `$this`, calls through
/// `parent::`, or calls an instance method through `self::` or `static::`.
fn reaches_instance(method: &StmtClassMethod<'_>, static_methods: &HashSet<String>) -> bool {
    let Some(body) = &method.stmt else {
        return false;
    };
    let mut found = false;
    inspect(body, &mut |node| {
        match node {
            Node::ExprVariable(variable) => {
                if !matches!(&variable.name, Some(Node::Identifier(name)) if text(name.value) != "$this") {
                    found = true;
                }
            }
            Node::ExprStaticCall(call) => match keyword(call.class.as_ref()).to_lowercase().as_str() {
                "parent" => found = true,
                "self" | "static" => {
                    if !call_name(node).is_some_and(|name| static_methods.contains(&name.to_lowercase())) {
                        found = true;
                    }
                }
                _ => {}
            },
            _ => {}
        }
        !found
    });
    found
}

fn keyword<'a>(class: Option<&Node<'a>>) -> &'a str {
    match class {
        Some(Node::Identifier(name)) => text(name.value),
        Some(Node::Name(name)) => match name.parts.as_deref().unwrap_or_default() {
            [Node::NamePart(part)] => text(part.value),
            _ => "",
        },
        _ => "",
    }
}

fn no_subclass_declares(class: &StmtClass<'_>, method_name: &str, registry: &Registry<'_, '_>) -> bool {
    if has_final_modifier(class) {
        return true;
    }
    let Some(class_name) = attributes_resolved_name(&class.attributes) else {
        return false;
    };
    let (declared, resolvable) =
        registry.descendant_declares_method(class_name.strip_prefix('\\').unwrap_or(class_name), method_name);
    resolvable && !declared
}

#[cfg(test)]
mod tests {
    use super::StaticDataProviderClassMethod;
    use crate::testing::assert_rule;

    #[test]
    fn makes_data_providers_static() {
        let source = r#"<?php
use PHPUnit\Framework\TestCase;
final class SomeTest extends TestCase
{
    /**
     * @dataProvider provideData()
     * @dataProvider provideMoreData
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
        yield self::provideData();
    }
}"#;

        assert_rule(
            &StaticDataProviderClassMethod,
            source,
            r#"<?php
use PHPUnit\Framework\TestCase;
final class SomeTest extends TestCase
{
    /**
     * @dataProvider provideData()
     * @dataProvider provideMoreData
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
        yield self::provideData();
    }
}"#,
        );
    }

    #[test]
    fn makes_an_abstract_provider_static() {
        let source = r#"<?php
use PHPUnit\Framework\TestCase;
abstract class SomeTestCase extends TestCase
{
    /**
     * @dataProvider provideData
     */
    public function test()
    {
    }
    public abstract function provideData();
}"#;

        assert_rule(
            &StaticDataProviderClassMethod,
            source,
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
    abstract public static function provideData();
}"#,
        );
    }

    #[test]
    fn leaves_a_provider_reaching_the_instance_untouched() {
        let source = r#"<?php
use PHPUnit\Framework\TestCase;
final class SomeTest extends TestCase
{
    /**
     * @dataProvider provideData
     * @dataProvider provideMoreData
     * @dataProvider provideOtherData
     */
    public function test()
    {
    }
    public function provideData()
    {
        yield [$this->createMock(Foo::class)];
    }
    public function provideMoreData()
    {
        yield self::helper();
    }
    public function provideOtherData()
    {
        yield parent::provide();
    }
    private function helper()
    {
        return [1];
    }
}"#;

        assert_rule(&StaticDataProviderClassMethod, source, source);
    }

    #[test]
    fn leaves_a_provider_a_subclass_redeclares_untouched() {
        let source = r#"<?php
use PHPUnit\Framework\TestCase;
abstract class SomeTestCase extends TestCase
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
final class ChildTest extends SomeTestCase
{
    public function provideData()
    {
        yield [2];
    }
}"#;

        assert_rule(&StaticDataProviderClassMethod, source, source);
    }

    #[test]
    fn leaves_a_class_with_a_project_parent_or_an_interface_untouched() {
        let source = r#"<?php
final class SomeTest extends AbstractTestCase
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
final class OtherTest extends \PHPUnit\Framework\TestCase implements Provider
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
}"#;

        assert_rule(&StaticDataProviderClassMethod, source, source);
    }
}
