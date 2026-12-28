//! Drops a private method nothing in its class calls - as a call, a callable
//! string or a `@dataProvider` tag. In a final class that extends and
//! implements nothing, a call on a property typed with another class does not
//! count. Classes where a call may hide behind a computed name, `__call` or a
//! used trait are left alone.

mod foreign;

use std::collections::HashSet;

use php_parser::ast::{Node, StmtClass, StmtClassMethod};
use php_parser::visitor::nsresolver::attributes_resolved_name;

use rustor_base::methodusage;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docclass::{self, Imports};
use rustor_base::rule::internal::{includedfile, nodeutil, nodewalk};

/// Removes a private method its class never calls.
pub struct RemoveUnusedPrivateMethod;

impl Rule for RemoveUnusedPrivateMethod {
    fn name(&self) -> &'static str {
        "remove-unused-private-method"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["private"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let imports = docclass::collect(root);
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            if !matches!(node, Node::StmtClass(_)) {
                return true;
            }
            // a removed method may hold the last call of another one
            while let Some(unused) = unused_methods(node, &imports).filter(|unused| !unused.is_empty()) {
                let Node::StmtClass(class) = node else {
                    break;
                };
                let Some(statements) = class.stmts.as_mut() else {
                    break;
                };
                if includedfile::has_included_file(statements) {
                    break;
                }
                nodewalk::remove_statements(arena, statements, &mut |statement| {
                    unused.contains(&(std::ptr::from_ref(statement.attributes()) as usize))
                });
                changed = true;
            }
            true
        });
        changed
    }
}

/// The addresses of the unused private methods of a class, none when the
/// class is left alone.
fn unused_methods(class_node: &Node<'_>, imports: &Imports) -> Option<HashSet<usize>> {
    let Node::StmtClass(class) = class_node else {
        return None;
    };
    // an anonymous class is skipped, as Rector does
    if class.name.is_none() || uses_trait_or_magic_call(class) {
        return None;
    }
    let mut used_names = collect_used_names(class_node)?;
    for name in foreign::foreign_only_names(class_node, imports) {
        used_names.remove(&name);
    }
    Some(
        class
            .stmts
            .iter()
            .flatten()
            .filter(|statement| is_unused_private_method(statement, &used_names))
            .map(|statement| std::ptr::from_ref(statement.attributes()) as usize)
            .collect(),
    )
}

/// Whether the class uses a trait, whose body may call the private method, or
/// declares `__call`/`__callStatic`.
fn uses_trait_or_magic_call(class: &StmtClass<'_>) -> bool {
    class.stmts.iter().flatten().any(|statement| match statement {
        Node::StmtTraitUse(_) => true,
        Node::StmtClassMethod(method) => nodeutil::identifier_name(method.name.as_ref())
            .is_some_and(|name| name.eq_ignore_ascii_case("__call") || name.eq_ignore_ascii_case("__callstatic")),
        _ => false,
    })
}

/// The lowercased method names the class body reaches: literal calls, string
/// literals (and the method part of a `'self::name'` string on this class) and every
/// `@dataProvider` tag in its comments. None when a call or a callable array
/// has a computed name.
fn collect_used_names(class_node: &Node<'_>) -> Option<HashSet<String>> {
    let mut names = HashSet::new();
    if methodusage::collect(Some(class_node), &mut names) || has_dynamic_callable_array(class_node) {
        return None;
    }
    nodewalk::inspect(class_node, &mut |node| {
        if let Node::ScalarEncapsedStringPart(part) = node {
            names.insert(nodeutil::text(part.value).to_string());
        }
        true
    });
    let class_name = match class_node {
        Node::StmtClass(class) => attributes_resolved_name(&class.attributes).unwrap_or_default(),
        _ => "",
    };
    let mut used_names = HashSet::new();
    for name in names {
        let lowered = name.to_lowercase();
        if let Some(index) = lowered.rfind("::")
            && is_callable_class_part(&lowered[..index], class_name)
        {
            used_names.insert(lowered[index + 2..].to_string());
        }
        used_names.insert(lowered);
    }
    for provider in data_providers(&nodewalk::comment_text(class_node)) {
        used_names.insert(provider.to_lowercase());
    }
    Some(used_names)
}

/// Whether the lowercased class part of a `'Class::method'` string names the
/// class: empty (an expression before it), `self`, `static` or a full or
/// partial class name.
fn is_callable_class_part(class_part: &str, class_name: &str) -> bool {
    let class_part = class_part.replace("\\\\", "\\");
    let class_part = class_part.trim_start_matches('\\');
    if matches!(class_part, "" | "self" | "static") {
        return true;
    }
    format!("\\{}", class_name.to_lowercase()).ends_with(&format!("\\{class_part}"))
}

/// The method names `@dataProvider name` tags name.
fn data_providers(text: &str) -> Vec<&str> {
    let mut names = Vec::new();
    let mut rest = text;
    while let Some(index) = rest.find("@dataProvider") {
        rest = &rest[index + "@dataProvider".len()..];
        let trimmed = rest.trim_start_matches([' ', '\t', '\n', '\r', '\x0c']);
        if trimmed.len() == rest.len() {
            continue;
        }
        let bytes = trimmed.as_bytes();
        if bytes
            .first()
            .is_none_or(|first| !(first.is_ascii_alphabetic() || *first == b'_'))
        {
            continue;
        }
        let end = bytes
            .iter()
            .position(|byte| !(byte.is_ascii_alphanumeric() || *byte == b'_'))
            .unwrap_or(bytes.len());
        names.push(&trimmed[..end]);
        rest = &trimmed[end..];
    }
    names
}

/// Whether the class builds a `[$this, $name]` style callable whose method part
/// is not a string literal.
fn has_dynamic_callable_array(class_node: &Node<'_>) -> bool {
    let mut found = false;
    nodewalk::inspect(class_node, &mut |node| {
        if let Node::ExprArray(array) = node
            && let Some([Node::ExprArrayItem(first), second]) = array.items.as_deref()
            && first.val.as_ref().is_some_and(is_self_reference)
            && let Node::ExprArrayItem(second) = second
            && !matches!(second.val, Some(Node::ScalarString(_)))
        {
            found = true;
        }
        true
    });
    found
}

/// Whether an expression names the current object or class: `$this`,
/// `self::class`, `static::class` or `__CLASS__`.
fn is_self_reference(node: &Node<'_>) -> bool {
    match node {
        Node::ExprVariable(variable) => nodeutil::identifier_name(variable.name.as_ref()) == Some("$this"),
        Node::ExprClassConstFetch(fetch) => {
            nodeutil::identifier_name(fetch.r#const.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("class"))
        }
        Node::ScalarMagicConstant(constant) => nodeutil::text(constant.value).eq_ignore_ascii_case("__CLASS__"),
        _ => false,
    }
}

/// Whether nette/di calls the method by reflection.
pub(crate) fn is_nette_hook(method: &StmtClassMethod<'_>) -> bool {
    nodeutil::has_attribute(
        method.attr_groups.as_deref().unwrap_or_default(),
        "Nette\\DI\\Attributes\\Hook",
    )
}

/// Whether a class statement is a private, concrete, non-magic method whose
/// name the class never reaches.
fn is_unused_private_method(statement: &Node<'_>, used_names: &HashSet<String>) -> bool {
    let Node::StmtClassMethod(method) = statement else {
        return false;
    };
    if !nodeutil::has_modifier(method, "private") || is_nette_hook(method) {
        return false;
    }
    // an abstract method has no body list to be dead code
    if !matches!(method.stmt, Some(Node::StmtStmtList(_))) {
        return false;
    }
    let Some(name) = nodeutil::identifier_name(method.name.as_ref()) else {
        return false;
    };
    !name.starts_with("__") && !used_names.contains(&name.to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::RemoveUnusedPrivateMethod;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveUnusedPrivateMethod, source, expected);
    }

    #[test]
    fn keeps_a_nette_hook() {
        let source = "<?php\nuse Nette\\DI\\Attributes\\Hook;\nfinal class SomeExtension\n{\n    #[Hook(Phase::Discover)]\n    private function discoverServices(): void\n    {\n    }\n}";
        check(source, source);
    }

    #[test]
    fn removes_a_method_with_another_attribute() {
        check(
            "<?php\nfinal class SomeClass\n{\n    #[\\Deprecated]\n    private function run(): void\n    {\n    }\n}",
            "<?php\nfinal class SomeClass\n{\n}",
        );
    }

    #[test]
    fn keeps_methods_of_a_class_that_includes_a_file() {
        for statement in [
            "require __DIR__ . '/template.php';",
            "return include 'template.php';",
            "echo (require_once 'template.php');",
        ] {
            let source = format!(
                "<?php\nclass SomeClass\n{{\n    public function render()\n    {{\n        {statement}\n    }}\n\n    private function escape($value)\n    {{\n        return $value;\n    }}\n}}"
            );
            check(&source, &source);
        }
    }

    #[test]
    fn removes_a_method_of_a_class_that_assigns_an_included_file() {
        check(
            "<?php\nclass SomeClass\n{\n    public function run()\n    {\n        $config = include 'config.php';\n    }\n\n    private function escape($value)\n    {\n        return $value;\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function run()\n    {\n        $config = include 'config.php';\n    }\n}",
        );
    }

    #[test]
    fn removes_a_private_method_nothing_calls() {
        check(
            r#"<?php
final class SomeController
{
    public function run()
    {
        return 5;
    }

    /**
     * Some docs.
     */
    private function skip()
    {
        return 10;
    }
}"#,
            r#"<?php
final class SomeController
{
    public function run()
    {
        return 5;
    }
}"#,
        );
    }

    #[test]
    fn removes_a_private_static_method_nothing_calls() {
        check(
            r#"<?php
class SomeClass
{
    private static function unused()
    {
    }

    public function run()
    {
    }
}"#,
            r#"<?php
class SomeClass
{
    public function run()
    {
    }
}"#,
        );
    }

    #[test]
    fn removes_a_private_method_only_called_on_a_property_of_another_class() {
        check(
            r#"<?php
final class SomeController
{
    /**
     * @var AnotherCaller
     */
    private $anotherCaller;

    private OtherCaller $otherCaller;

    public function run()
    {
        $this->anotherCaller->skip();
        $this->otherCaller->skip();
    }

    private function skip()
    {
    }
}"#,
            r#"<?php
final class SomeController
{
    /**
     * @var AnotherCaller
     */
    private $anotherCaller;

    private OtherCaller $otherCaller;

    public function run()
    {
        $this->anotherCaller->skip();
        $this->otherCaller->skip();
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_method_called_on_a_property_of_the_same_class() {
        check(
            "<?php\nfinal class SomeClass\n{\n    private SomeClass $other;\n\n    public function run()\n    {\n        $this->other->skip();\n    }\n\n    private function skip()\n    {\n    }\n}",
            "<?php\nfinal class SomeClass\n{\n    private SomeClass $other;\n\n    public function run()\n    {\n        $this->other->skip();\n    }\n\n    private function skip()\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_method_called_on_another_class_property_in_a_non_final_class() {
        check(
            "<?php\nclass SomeClass\n{\n    private Other $other;\n\n    public function run()\n    {\n        $this->other->skip();\n    }\n\n    private function skip()\n    {\n    }\n}",
            "<?php\nclass SomeClass\n{\n    private Other $other;\n\n    public function run()\n    {\n        $this->other->skip();\n    }\n\n    private function skip()\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_method_called_on_this() {
        check(
            "<?php\nclass SomeClass\n{\n    public function run()\n    {\n        return $this->used();\n    }\n\n    private function used()\n    {\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function run()\n    {\n        return $this->used();\n    }\n\n    private function used()\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_method_called_statically_with_a_different_case() {
        check(
            "<?php\nclass SomeClass\n{\n    public function run()\n    {\n        return self::USED();\n    }\n\n    private static function used()\n    {\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function run()\n    {\n        return self::USED();\n    }\n\n    private static function used()\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_method_used_as_an_array_callable() {
        check(
            "<?php\nclass SomeClass\n{\n    public function run($items)\n    {\n        return array_map([$this, 'used'], $items);\n    }\n\n    private function used($item)\n    {\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function run($items)\n    {\n        return array_map([$this, 'used'], $items);\n    }\n\n    private function used($item)\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_method_used_as_a_self_callable_string() {
        check(
            "<?php\nclass SomeClass\n{\n    public function run($items)\n    {\n        return array_map('self::used', $items);\n    }\n\n    private static function used($item)\n    {\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function run($items)\n    {\n        return array_map('self::used', $items);\n    }\n\n    private static function used($item)\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_method_used_as_an_interpolated_or_namespaced_callable_string() {
        let source = "<?php\nnamespace App;\n\nfinal class SomeClass\n{\n    public function run($items, $class)\n    {\n        array_map(\"{$class}::first\", $items);\n        return array_map(__NAMESPACE__ . '\\\\SomeClass::second', $items);\n    }\n\n    private static function first($item)\n    {\n    }\n\n    private static function second($item)\n    {\n    }\n}";
        check(source, source);
    }

    #[test]
    fn removes_a_method_only_named_in_a_callable_string_of_another_class() {
        check(
            "<?php\nfinal class SomeClass\n{\n    public function run($items)\n    {\n        return array_map('OtherClass::process', $items);\n    }\n\n    private static function process($item)\n    {\n    }\n}",
            "<?php\nfinal class SomeClass\n{\n    public function run($items)\n    {\n        return array_map('OtherClass::process', $items);\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_data_provider_named_in_a_docblock() {
        check(
            "<?php\nclass SomeTest\n{\n    /**\n     * @dataProvider provideData\n     */\n    public function test($value)\n    {\n    }\n\n    private function provideData()\n    {\n    }\n}",
            "<?php\nclass SomeTest\n{\n    /**\n     * @dataProvider provideData\n     */\n    public function test($value)\n    {\n    }\n\n    private function provideData()\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_every_method_when_a_call_has_a_computed_name() {
        check(
            "<?php\nclass SomeClass\n{\n    public function run($name)\n    {\n        return $this->$name();\n    }\n\n    private function unused()\n    {\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function run($name)\n    {\n        return $this->$name();\n    }\n\n    private function unused()\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_every_method_when_a_callable_array_has_a_computed_name() {
        check(
            "<?php\nclass SomeClass\n{\n    public function run($name)\n    {\n        return call_user_func([$this, $name]);\n    }\n\n    private function unused()\n    {\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function run($name)\n    {\n        return call_user_func([$this, $name]);\n    }\n\n    private function unused()\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_every_method_of_a_class_with_call() {
        check(
            "<?php\nclass SomeClass\n{\n    public function __call($name, $args)\n    {\n    }\n\n    private function unused()\n    {\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function __call($name, $args)\n    {\n    }\n\n    private function unused()\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_every_method_of_a_class_using_a_trait() {
        check(
            "<?php\nclass SomeClass\n{\n    use SomeTrait;\n\n    private function unused()\n    {\n    }\n}",
            "<?php\nclass SomeClass\n{\n    use SomeTrait;\n\n    private function unused()\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_private_constructor() {
        check(
            "<?php\nclass SomeClass\n{\n    private function __construct()\n    {\n    }\n}",
            "<?php\nclass SomeClass\n{\n    private function __construct()\n    {\n    }\n}",
        );
    }

    #[test]
    fn skips_a_trait() {
        check(
            "<?php\ntrait SomeTrait\n{\n    private function unused()\n    {\n    }\n}",
            "<?php\ntrait SomeTrait\n{\n    private function unused()\n    {\n    }\n}",
        );
    }

    #[test]
    fn skips_an_anonymous_class() {
        check(
            "<?php\n$object = new class {\n    private function unused()\n    {\n    }\n};",
            "<?php\n$object = new class {\n    private function unused()\n    {\n    }\n};",
        );
    }

    #[test]
    fn keeps_a_protected_method() {
        check(
            "<?php\nclass SomeClass\n{\n    protected function unused()\n    {\n    }\n}",
            "<?php\nclass SomeClass\n{\n    protected function unused()\n    {\n    }\n}",
        );
    }

    #[test]
    fn skips_a_method_used_in_an_array_callable_with_a_string_class_name() {
        let source = r#"<?php

namespace Rector\Tests\DeadCode\Rector\ClassMethod\RemoveUnusedPrivateMethodRector\Fixture;

final class SkipArrayCallablesStringClassName
{
    public function run()
    {
        $array  = [3, 2, 1];

        usort($array, ['Rector\Tests\DeadCode\Rector\ClassMethod\RemoveUnusedPrivateMethodRector\Fixture\SkipArrayCallablesStringClassName', 'sort']);

        return $array;
    }

    private static function sort($a, $b)
    {
        return $a <=> $b;
    }
}"#;
        check(source, source);
    }

    #[test]
    fn removes_a_private_method_only_called_on_an_unrelated_intersection() {
        check(
            r#"<?php
interface FirstInterface
{
}

interface SecondInterface
{
}

abstract class SomeClass
{
    public function run(FirstInterface&SecondInterface $another)
    {
        $another->getDefaultIndent();

        return [$another, 'getDefaultIndent'];
    }

    private function getDefaultIndent()
    {
        return '    ';
    }
}"#,
            r#"<?php
interface FirstInterface
{
}

interface SecondInterface
{
}

abstract class SomeClass
{
    public function run(FirstInterface&SecondInterface $another)
    {
        $another->getDefaultIndent();

        return [$another, 'getDefaultIndent'];
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_private_method_called_on_a_union_with_self() {
        let source = r#"<?php
abstract class SomeClass
{
    public function run(self|\DateTime $another)
    {
        return [$another->getDefaultIndent(), [$another, 'getDefaultIndent']];
    }

    private function getDefaultIndent()
    {
        return '    ';
    }
}"#;
        check(source, source);
    }
}
