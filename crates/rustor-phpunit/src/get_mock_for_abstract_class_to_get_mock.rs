//! Turns `getMockForAbstractClass()`, removed in PHPUnit 12, into `getMock()` with the abstract methods listed in
//! `onlyMethods()`, and into `createMock()` for an interface - port of Rector's
//! GetMockForAbstractClassToGetMockRector. The mocked class and everything above it must be known.

use std::sync::Arc;

use php_parser::ast::{Arena, ExprArray, ExprMethodCall, Node};
use php_parser::token::TokenId;
use php_parser::visitor::nsresolver::{resolve_names, resolved_name};

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::{positional_arguments, string_value};
use rustor_base::rule::internal::localcallee::is_this;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::phpunit::{TestClasses, inspect_body_mut, rename_call};
use rustor_base::rule::internal::snippet;
use rustor_base::rule::internal::symfony::append_item;
use rustor_base::rule::internal::tokens;

const METHOD_NAME: &str = "getMockForAbstractClass";

/// Builder methods with the same effect on both getMockForAbstractClass() and getMock()
const SAFE_BUILDER_METHODS: [&str; 8] = [
    "setConstructorArgs",
    "setMockClassName",
    "disableOriginalConstructor",
    "enableOriginalConstructor",
    "disableOriginalClone",
    "enableOriginalClone",
    "disableArgumentCloning",
    "enableArgumentCloning",
];

/// Turns `$this->getMockForAbstractClass(Foo::class)` into
/// `$this->getMockBuilder(Foo::class)->onlyMethods(['bar'])->getMock()`.
#[derive(Default)]
pub struct GetMockForAbstractClassToGetMock {
    signatures: Option<Arc<Collector>>,
    class_registry: Option<Arc<Registry>>,
}

impl GetMockForAbstractClassToGetMock {
    /// Knows the methods of the project classes and its vendor.
    pub fn with_collector(signatures: Arc<Collector>) -> Self {
        GetMockForAbstractClassToGetMock {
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

impl Rule for GetMockForAbstractClassToGetMock {
    fn name(&self) -> &'static str {
        "get-mock-for-abstract-class-to-get-mock"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["getmockforabstractclass"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let Some(signatures) = self.signatures.as_deref() else {
            return false;
        };
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let mut changed = false;
        test_classes.each_mut(root, &mut |class| {
            let Node::StmtClass(class) = class else {
                return;
            };
            inspect_body_mut(class, &mut |node| {
                changed |= refactor(context.arena, node, signatures).is_some();
                true
            });
        });
        if changed {
            // the rules after this one read the class names of the new calls
            resolve_names(context.arena, root);
        }
        changed
    }
}

/// The class a mock is made of.
struct Mocked<'c> {
    is_interface: bool,
    abstract_methods: Vec<&'c str>,
}

fn refactor<'a>(arena: &'a Arena, node: &mut Node<'a>, signatures: &Collector) -> Option<()> {
    let Node::ExprMethodCall(call) = node else {
        return None;
    };
    if !is_named(call, METHOD_NAME) {
        return None;
    }
    if is_this(call.var.as_ref()) {
        return refactor_test_case_call(arena, node, signatures);
    }

    let builder = read_builder(call.var.as_ref()?)?;
    let mocked = mocked_class(builder.class_name, signatures)?;
    if builder.has_only_methods {
        add_missing_methods(arena, only_methods_array(call.var.as_mut()?)?, &mocked.abstract_methods);
    } else if !mocked.is_interface {
        insert_only_methods(arena, call, &mocked.abstract_methods)?;
    }
    rename_call(arena, node, "getMock");
    Some(())
}

/// Rewrites `$this->getMockForAbstractClass(Foo::class)`, with the constructor arguments as the second one at most.
fn refactor_test_case_call<'a>(arena: &'a Arena, node: &mut Node<'a>, signatures: &Collector) -> Option<()> {
    let Node::ExprMethodCall(call) = &*node else {
        return None;
    };
    let arguments = positional_arguments(call.args.as_deref()?)?;
    let (class_name, constructor_arguments) = match arguments.as_slice() {
        [class_name] => (class_name.expr.as_ref()?, None),
        [class_name, constructor_arguments] => (class_name.expr.as_ref()?, constructor_arguments.expr.as_ref()),
        _ => return None,
    };
    let mocked = mocked_class(class_name, signatures)?;
    if mocked.is_interface {
        if constructor_arguments.is_some() {
            return None;
        }
        rename_call(arena, node, "createMock");
        return Some(());
    }
    let constructor_call = constructor_arguments
        .map(|arguments| format!("->setConstructorArgs({})", snippet::print(arguments)))
        .unwrap_or_default();
    let code = format!(
        "$this->getMockBuilder({}){constructor_call}->onlyMethods({})->getMock()",
        snippet::print(class_name),
        printed_list(&mocked.abstract_methods),
    );
    let new_call = snippet::parse_expression(arena, &code)?;
    *node = snippet::replacement(arena, new_call, node);
    Some(())
}

struct Builder<'t, 'a> {
    class_name: &'t Node<'a>,
    has_only_methods: bool,
}

/// Reads a chain starting with `$this->getMockBuilder()`, of methods that keep their meaning, and at most one
/// `onlyMethods()` with a plain list of names.
fn read_builder<'t, 'a>(node: &'t Node<'a>) -> Option<Builder<'t, 'a>> {
    let mut has_only_methods = false;
    let mut current = node;
    loop {
        let Node::ExprMethodCall(call) = current else {
            return None;
        };
        if is_named(call, "getMockBuilder") {
            if !is_this(call.var.as_ref()) {
                return None;
            }
            let arguments = positional_arguments(call.args.as_deref()?)?;
            return Some(Builder {
                class_name: arguments.first()?.expr.as_ref()?,
                has_only_methods,
            });
        }
        if is_named(call, "onlyMethods") {
            let arguments = positional_arguments(call.args.as_deref()?)?;
            let [argument] = arguments.as_slice() else {
                return None;
            };
            let Some(Node::ExprArray(array)) = &argument.expr else {
                return None;
            };
            if has_only_methods || method_names(array).is_none() {
                return None;
            }
            has_only_methods = true;
        } else if !SAFE_BUILDER_METHODS.iter().any(|name| is_named(call, name)) {
            return None;
        }
        current = call.var.as_ref()?;
    }
}

/// The class `Foo::class` or `'Foo'` names, once it is known whole.
fn mocked_class<'c>(expr: &Node<'_>, signatures: &'c Collector) -> Option<Mocked<'c>> {
    let class_name = match expr {
        Node::ExprClassConstFetch(fetch) => identifier_name(fetch.r#const.as_ref())?
            .eq_ignore_ascii_case("class")
            .then(|| resolved_name(fetch.class.as_ref()?).map(str::to_string))??,
        _ => String::from_utf8(string_value(expr)?).ok()?,
    };
    Some(Mocked {
        is_interface: signatures.is_interface(&class_name)?,
        abstract_methods: signatures.abstract_method_names(&class_name)?,
    })
}

/// The array of the `onlyMethods()` call of a chain [`read_builder`] accepted.
fn only_methods_array<'t, 'a>(node: &'t mut Node<'a>) -> Option<&'t mut ExprArray<'a>> {
    let mut current = node;
    loop {
        let Node::ExprMethodCall(call) = current else {
            return None;
        };
        if is_named(call, "onlyMethods") {
            let Some(Node::Argument(argument)) = call.args.as_mut()?.first_mut() else {
                return None;
            };
            return match &mut argument.expr {
                Some(Node::ExprArray(array)) => Some(&mut **array),
                _ => None,
            };
        }
        current = call.var.as_mut()?;
    }
}

/// The names a `['foo', 'bar']` list holds, none for any other array.
fn method_names(array: &ExprArray<'_>) -> Option<Vec<String>> {
    let mut names = Vec::new();
    for item in array.items.iter().flatten() {
        let Node::ExprArrayItem(item) = item else {
            return None;
        };
        // a trailing comma leaves an empty item
        let Some(value) = &item.val else {
            continue;
        };
        if item.key.is_some() || item.ellipsis_tkn.is_some() || !matches!(value, Node::ScalarString(_)) {
            return None;
        }
        names.push(String::from_utf8(string_value(value)?).ok()?);
    }
    Some(names)
}

fn add_missing_methods<'a>(arena: &'a Arena, array: &mut ExprArray<'a>, abstract_methods: &[&str]) {
    let listed = method_names(array).unwrap_or_default();
    for name in abstract_methods {
        if listed.iter().any(|listed| listed == name) {
            continue;
        }
        if let Some(Node::ExprArray(list)) = snippet::parse_expression(arena, &printed_list(&[name]))
            && let Some(item) = list.items.as_mut().and_then(|items| items.pop())
        {
            append_item(arena, array, item, None);
        }
    }
}

/// Puts `->onlyMethods([...])` before the last call of the chain, on a line of its own when that call has one.
fn insert_only_methods<'a>(arena: &'a Arena, call: &mut ExprMethodCall<'a>, names: &[&str]) -> Option<()> {
    let code = format!("$builder->onlyMethods({})", printed_list(names));
    let mut only_methods = snippet::parse_expression(arena, &code)?;
    let Node::ExprMethodCall(inserted) = &mut only_methods else {
        return None;
    };
    let trivia = call
        .object_operator_tkn
        .and_then(|arrow| arrow.free_floating)
        .unwrap_or_default();
    // a comment stays with the last call
    let line = trivia.first().filter(|first| first.id == TokenId::T_WHITESPACE);
    if let (Some(line), Some(arrow)) = (line, inserted.object_operator_tkn) {
        let line = tokens::whitespace(arena, &String::from_utf8_lossy(line.bytes()));
        inserted.object_operator_tkn = Some(tokens::with_trivia(arena, arrow, line));
    }
    inserted.var = call.var.take();
    call.var = Some(only_methods);
    Some(())
}

fn printed_list(names: &[&str]) -> String {
    let names: Vec<String> = names.iter().map(|name| format!("'{name}'")).collect();
    format!("[{}]", names.join(", "))
}

fn is_named(call: &ExprMethodCall<'_>, name: &str) -> bool {
    identifier_name(call.method.as_ref()).is_some_and(|method| method.eq_ignore_ascii_case(name))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::GetMockForAbstractClassToGetMock;
    use rustor_base::testing::{assert_rule, collector};

    const SOURCE: &str = "<?php
namespace App;
interface Named { public function getName(): string; public function getSize(): int; }
trait RootAware { abstract protected function getRoot(): string; }
abstract class Top implements Named { abstract protected function getSecret(): string; }
abstract class Child extends Top { use RootAware; public function getSize(): int { return 5; } }
abstract class Plain { public function getSize(): int { return 5; } }
abstract class Lost extends Missing { abstract public function getName(): string; }
";

    fn assert_body(body: &str, expected: &str) {
        let rule = GetMockForAbstractClassToGetMock::with_collector(Arc::new(collector(&[SOURCE])));
        let file = |body: &str| {
            format!(
                "<?php\n\nnamespace App;\n\nuse PHPUnit\\Framework\\TestCase;\n\nfinal class SomeTest extends TestCase\n{{\n    public function test(): void\n    {{\n        {body}\n    }}\n}}\n"
            )
        };
        assert_rule(&rule, &file(body), &file(expected));
    }

    #[test]
    fn test_case_call() {
        assert_body(
            "$mock = $this->getMockForAbstractClass(Child::class);",
            "$mock = $this->getMockBuilder(Child::class)->onlyMethods(['getName', 'getRoot', 'getSecret'])->getMock();",
        );
        assert_body(
            "$mock = $this->getMockForAbstractClass('App\\\\Plain', ['a', $b]);",
            "$mock = $this->getMockBuilder('App\\\\Plain')->setConstructorArgs(['a', $b])->onlyMethods([])->getMock();",
        );
    }

    #[test]
    fn interface() {
        assert_body(
            "$mock = $this->getMockForAbstractClass(Named::class);",
            "$mock = $this->createMock(Named::class);",
        );
        assert_body(
            "$mock = $this->getMockBuilder(Named::class)->getMockForAbstractClass();",
            "$mock = $this->getMockBuilder(Named::class)->getMock();",
        );
    }

    #[test]
    fn builder_without_only_methods() {
        assert_body(
            "$mock = $this->getMockBuilder(Child::class)\n            ->disableOriginalConstructor()\n            ->getMockForAbstractClass();",
            "$mock = $this->getMockBuilder(Child::class)\n            ->disableOriginalConstructor()\n            ->onlyMethods(['getName', 'getRoot', 'getSecret'])\n            ->getMock();",
        );
        assert_body(
            "$mock = $this->getMockBuilder(Child::class)\n            // note\n            ->getMockForAbstractClass();",
            "$mock = $this->getMockBuilder(Child::class)\n            ->onlyMethods(['getName', 'getRoot', 'getSecret'])\n            // note\n            ->getMock();",
        );
    }

    #[test]
    fn builder_with_only_methods() {
        assert_body(
            "$mock = $this->getMockBuilder(Child::class)\n            ->onlyMethods([\n                'getSize',\n                'getName',\n            ])\n            ->getMockForAbstractClass();",
            "$mock = $this->getMockBuilder(Child::class)\n            ->onlyMethods([\n                'getSize',\n                'getName',\n                'getRoot',\n                'getSecret',\n            ])\n            ->getMock();",
        );
        assert_body(
            "$mock = $this->getMockBuilder(Child::class)->onlyMethods([])->getMockForAbstractClass();",
            "$mock = $this->getMockBuilder(Child::class)->onlyMethods(['getName', 'getRoot', 'getSecret'])->getMock();",
        );
    }

    #[test]
    fn keeps_the_rest() {
        for body in [
            "$mock = $this->getMockForAbstractClass(Unknown::class);",
            "$mock = $this->getMockForAbstractClass(Lost::class);",
            "$mock = $this->getMockForAbstractClass(RootAware::class);",
            "$mock = $this->getMockForAbstractClass(Child::class, [], 'SomeMock');",
            "$mock = $this->getMockForAbstractClass(Named::class, []);",
            "$mock = $this->getMockForAbstractClass(originalClassName: Child::class);",
            "$mock = $this->getMockForAbstractClass(...);",
            "$mock = $this->getMockForAbstractClass($className);",
            "$mock = $this->getMockBuilder(Child::class)->onlyMethods($methods)->getMockForAbstractClass();",
            "$mock = $this->getMockBuilder(Child::class)->onlyMethods(['getSize', ...$methods])->getMockForAbstractClass();",
            "$mock = $this->getMockBuilder(Child::class)->addMethods(['getMagic'])->getMockForAbstractClass();",
            "$mock = $builder->getMockForAbstractClass();",
        ] {
            assert_body(body, body);
        }
    }
}
