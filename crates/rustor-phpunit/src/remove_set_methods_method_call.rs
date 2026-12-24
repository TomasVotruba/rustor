//! Removes setMethods(), dropped from PHPUnit's MockBuilder in PHPUnit 10.

use std::sync::Arc;

use php_parser::ast::Node;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall::plain_string;
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{comment_text, replace};
use rustor_base::rule::internal::phpunit::{
    CallSet, TestClasses, call_name, call_positional_arguments, rewrite_call_in_place,
};
use rustor_base::rule::internal::snippet::parse_expression;

/// Drops `->setMethods([...])` from a `$this->getMockBuilder(Foo::class)` chain.
///
/// The `@method` tags of the mocked class it lists stay mocked, renamed to `->addMethods([...])`.
#[derive(Default)]
pub struct RemoveSetMethodsMethodCall {
    class_registry: Option<Arc<Registry>>,
    signatures: Option<Arc<Collector>>,
}

impl RemoveSetMethodsMethodCall {
    /// Reads the `@method` tags of the mocked classes from project-wide data.
    pub fn with_collector(signatures: Arc<Collector>) -> Self {
        RemoveSetMethodsMethodCall {
            signatures: Some(signatures),
            ..Self::default()
        }
    }

    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

enum Change {
    Drop,
    AddMethods(Vec<String>),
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
        let signatures = self.signatures.as_deref();
        let mut changed = false;
        replace(root, &mut |node| match change_of(node, &calls, signatures)? {
            Change::Drop => match node {
                Node::ExprMethodCall(call) => {
                    changed = true;
                    call.var.take()
                }
                _ => None,
            },
            Change::AddMethods(names) => {
                let quoted: Vec<String> = names.iter().map(|name| format!("'{name}'")).collect();
                let Some(Node::ExprFunctionCall(call)) =
                    parse_expression(arena, &format!("f([{}])", quoted.join(", ")))
                else {
                    return None;
                };
                let arguments = call.args.take().map(|arguments| arguments.into_iter().collect());
                rewrite_call_in_place(arena, node, "addMethods", arguments.unwrap_or_default());
                changed = true;
                None
            }
        });
        changed
    }
}

fn change_of(node: &Node<'_>, calls: &CallSet, signatures: Option<&Collector>) -> Option<Change> {
    let Node::ExprMethodCall(call) = node else {
        return None;
    };
    if !call_name(node).is_some_and(|name| name.eq_ignore_ascii_case("setMethods")) {
        return None;
    }
    let builder = mock_builder_call(call.var.as_ref(), calls)?;
    let arguments = call_positional_arguments(node)?;
    let magic = magic_method_names(builder, &arguments, signatures);
    if !magic.is_empty() {
        return Some(Change::AddMethods(magic));
    }
    // a comment between the calls would go with the dropped one
    let var = call.var.as_ref()?;
    (comment_text(node) == comment_text(var)).then_some(Change::Drop)
}

/// The listed methods the mocked class declares by its `@method` tags, in the order listed.
fn magic_method_names(
    builder: &Node<'_>,
    arguments: &[&php_parser::ast::Argument<'_>],
    signatures: Option<&Collector>,
) -> Vec<String> {
    let Some(tags) = mocked_class(builder).and_then(|class| signatures?.method_tags(&class)) else {
        return Vec::new();
    };
    if tags.is_empty() {
        return Vec::new();
    }
    let Some(Some(Node::ExprArray(methods))) = arguments.first().map(|argument| &argument.expr) else {
        return Vec::new();
    };
    methods
        .items
        .iter()
        .flatten()
        .filter_map(|item| match item {
            Node::ExprArrayItem(item) => item.val.as_ref().and_then(plain_string),
            _ => None,
        })
        .filter(|name| tags.iter().any(|tag| tag == name))
        .map(str::to_string)
        .collect()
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

/// The class a getMockBuilder() call mocks, by `Foo::class` or a string.
fn mocked_class(builder: &Node<'_>) -> Option<String> {
    let arguments = call_positional_arguments(builder)?;
    let argument = arguments.first()?.expr.as_ref()?;
    if let Some(name) = plain_string(argument) {
        return Some(name.to_string());
    }
    let Node::ExprClassConstFetch(fetch) = argument else {
        return None;
    };
    match &fetch.r#const {
        Some(Node::Identifier(constant)) if text(constant.value).eq_ignore_ascii_case("class") => {}
        _ => return None,
    }
    resolved_name(fetch.class.as_ref()?).map(str::to_string)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::RemoveSetMethodsMethodCall;
    use rustor_base::classsignature::Collector;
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
    fn drops_a_list_of_methods() {
        let source = r#"<?php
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
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $someMock = $this->getMockBuilder(SomeClass::class)
            ->disableOriginalConstructor()
            ->getMock();
    }
}"#,
        );
    }

    #[test]
    fn keeps_the_magic_methods_with_addmethods() {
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
        let mut signatures = Collector::new();
        rustor_base::testing::with_root(source, |_, root| signatures.collect(root));
        assert_rule(
            &RemoveSetMethodsMethodCall::with_collector(Arc::new(signatures)),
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
            ->addMethods(['magic'])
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
