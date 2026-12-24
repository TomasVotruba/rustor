//! Replaces setMethods(), removed from PHPUnit's MockBuilder in PHPUnit 10.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{ExprArray, Node};
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall::plain_string;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{comment_text, inspect, replace};
use rustor_base::rule::internal::phpunit::{CallSet, TestClasses, call_name, call_positional_arguments, rename_call};

/// Drops `->setMethods([])` from a `$this->getMockBuilder(Foo::class)` chain,
/// and renames `->setMethods(['run'])` to `->onlyMethods(['run'])`.
///
/// A non-empty list makes a partial mock, so it is kept as onlyMethods(), and
/// only when the mocked class is declared in the file with each listed method.
#[derive(Default)]
pub struct RemoveSetMethodsMethodCall {
    class_registry: Option<Arc<Registry>>,
}

impl RemoveSetMethodsMethodCall {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

enum Change {
    Drop,
    Rename,
}

impl Rule for RemoveSetMethodsMethodCall {
    fn name(&self) -> &'static str {
        "remove-set-methods-method-call"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let arena = context.arena;
        let calls = test_classes.calls(root);
        if calls.is_empty() {
            return false;
        }
        let classes = declared_methods(root);
        let mut changed = false;
        replace(root, &mut |node| match change_of(node, &calls, &classes)? {
            Change::Drop => match node {
                Node::ExprMethodCall(call) => {
                    changed = true;
                    call.var.take()
                }
                _ => None,
            },
            Change::Rename => {
                changed = true;
                rename_call(arena, node, "onlyMethods");
                None
            }
        });
        changed
    }
}

fn change_of(node: &Node<'_>, calls: &CallSet, classes: &HashMap<String, HashSet<String>>) -> Option<Change> {
    let Node::ExprMethodCall(call) = node else {
        return None;
    };
    if !call_name(node).is_some_and(|name| name.eq_ignore_ascii_case("setMethods")) {
        return None;
    }
    let builder = mock_builder_call(call.var.as_ref(), calls)?;
    let arguments = call_positional_arguments(node)?;
    let [argument] = arguments.as_slice() else {
        return None;
    };
    let Some(Node::ExprArray(methods)) = &argument.expr else {
        return None;
    };
    if methods.items.as_deref().unwrap_or_default().is_empty() {
        // a comment between the calls would go with the dropped one
        let var = call.var.as_ref()?;
        return (comment_text(node) == comment_text(var)).then_some(Change::Drop);
    }
    let declared = mocked_class(builder, classes)?;
    declares_methods(declared, methods).then_some(Change::Rename)
}

/// The declared method names, lowercased, of every named class in the file,
/// by lowercased class name.
fn declared_methods(root: &Node<'_>) -> HashMap<String, HashSet<String>> {
    let mut classes = HashMap::new();
    inspect(root, &mut |node| {
        if let Node::StmtClass(class) = node
            && let Some(name) = attributes_resolved_name(&class.attributes)
        {
            let methods = class
                .stmts
                .iter()
                .flatten()
                .filter_map(|statement| match statement {
                    Node::StmtClassMethod(method) => identifier_name(method.name.as_ref()),
                    _ => None,
                })
                .map(str::to_lowercase)
                .collect();
            classes.insert(name.strip_prefix('\\').unwrap_or(name).to_lowercase(), methods);
        }
        true
    });
    classes
}

/// Walks a call chain back to its `$this->getMockBuilder()`.
fn mock_builder_call<'t, 'a>(mut expr: Option<&'t Node<'a>>, calls: &CallSet) -> Option<&'t Node<'a>> {
    loop {
        let node = expr?;
        let Node::ExprMethodCall(call) = node else {
            return None;
        };
        if calls.contains(node) && call_name(node).is_some_and(|name| name.eq_ignore_ascii_case("getMockBuilder")) {
            return Some(node);
        }
        expr = call.var.as_ref();
    }
}

/// The methods of the class declared in the file that a getMockBuilder() call
/// mocks by `Foo::class`.
fn mocked_class<'c>(builder: &Node<'_>, classes: &'c HashMap<String, HashSet<String>>) -> Option<&'c HashSet<String>> {
    let arguments = call_positional_arguments(builder)?;
    let [argument] = arguments.as_slice() else {
        return None;
    };
    let Some(Node::ExprClassConstFetch(fetch)) = &argument.expr else {
        return None;
    };
    match &fetch.r#const {
        Some(Node::Identifier(constant)) if text(constant.value).eq_ignore_ascii_case("class") => {}
        _ => return None,
    }
    let name = resolved_name(fetch.class.as_ref()?)?;
    classes.get(&name.strip_prefix('\\').unwrap_or(name).to_lowercase())
}

/// Whether every item of the list is a string literal naming a method the
/// class declares.
fn declares_methods(declared: &HashSet<String>, methods: &ExprArray<'_>) -> bool {
    methods.items.iter().flatten().all(|item| {
        let Node::ExprArrayItem(item) = item else {
            return false;
        };
        if item.key.is_some() {
            return false;
        }
        item.val
            .as_ref()
            .and_then(plain_string)
            .is_some_and(|name| declared.contains(&name.to_lowercase()))
    })
}

#[cfg(test)]
mod tests {
    use super::RemoveSetMethodsMethodCall;
    use rustor_base::testing::assert_rule;

    #[test]
    fn drops_an_empty_method_list() {
        let source = r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $someMock = $this->getMockBuilder(SomeClass::class)
            ->setMethods([])
            ->getMock();
    }
}"#;
        assert_rule(
            &RemoveSetMethodsMethodCall::default(),
            source,
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $someMock = $this->getMockBuilder(SomeClass::class)
            ->getMock();
    }
}"#,
        );
    }

    #[test]
    fn renames_a_list_of_declared_methods_to_onlymethods() {
        let source = r#"<?php
class SomeClass
{
    public function run()
    {
    }
}
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $someMock = $this->getMockBuilder(SomeClass::class)
            ->disableOriginalConstructor()
            ->setMethods(['run'])
            ->getMock();
    }
}"#;
        assert_rule(
            &RemoveSetMethodsMethodCall::default(),
            source,
            r#"<?php
class SomeClass
{
    public function run()
    {
    }
}
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $someMock = $this->getMockBuilder(SomeClass::class)
            ->disableOriginalConstructor()
            ->onlyMethods(['run'])
            ->getMock();
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_list_on_a_class_declared_elsewhere_untouched() {
        let source = r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $someMock = $this->getMockBuilder(SomeClass::class)
            ->setMethods(['run'])
            ->getMock();
    }
}"#;
        assert_rule(
            &RemoveSetMethodsMethodCall::default(),
            source,
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $someMock = $this->getMockBuilder(SomeClass::class)
            ->setMethods(['run'])
            ->getMock();
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_magic_method_untouched() {
        let source = r#"<?php
/**
 * @method void magic()
 */
class SomeClass
{
    public function run()
    {
    }
}
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $someMock = $this->getMockBuilder(SomeClass::class)
            ->setMethods(['run', 'magic'])
            ->getMock();
    }
}"#;
        assert_rule(
            &RemoveSetMethodsMethodCall::default(),
            source,
            r#"<?php
/**
 * @method void magic()
 */
class SomeClass
{
    public function run()
    {
    }
}
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $someMock = $this->getMockBuilder(SomeClass::class)
            ->setMethods(['run', 'magic'])
            ->getMock();
    }
}"#,
        );
    }

    #[test]
    fn leaves_an_unrelated_setmethods_untouched() {
        let source = r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $someMock = $this->setMethods([]);
        $other = $this->getMockBuilder(SomeClass::class)->setMethods(...);
    }
}"#;
        assert_rule(
            &RemoveSetMethodsMethodCall::default(),
            source,
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $someMock = $this->setMethods([]);
        $other = $this->getMockBuilder(SomeClass::class)->setMethods(...);
    }
}"#,
        );
    }
}
