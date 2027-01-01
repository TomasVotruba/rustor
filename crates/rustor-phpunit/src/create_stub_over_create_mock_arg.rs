//! Turns a `$this->createMock(...)` that is never configured into
//! createStub() (PHPUnit 12): one passed straight as an argument, listed in an
//! array, or assigned to a variable nothing mocks with.

use std::cell::OnceCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

use php_parser::ast::{ExprFunctionCall, ExprMethodCall, Node, StmtClass, StmtClassMethod};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classmember::methods;
use rustor_base::rule::internal::docblock::{doc_comment, method_leading_token};
use rustor_base::rule::internal::flow::{Atom, TypeMap};
use rustor_base::rule::internal::localcallee;
use rustor_base::rule::internal::localvalue::Values;
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::phpunit::{
    MockUsage, TestClasses, call_name, class_has_expects_call, create_mock_call, is_test_method, rename_call,
    variable_name,
};

/// Renames unconfigured createMock() calls in a test class to createStub().
#[derive(Default)]
pub struct CreateStubOverCreateMockArg {
    signatures: Option<Arc<Collector>>,
    class_registry: Option<Arc<Registry>>,
}

impl CreateStubOverCreateMockArg {
    pub fn new() -> Self {
        Self::default()
    }

    /// Also resolves callees other files declare.
    pub fn with_collector(signatures: Arc<Collector>) -> Self {
        Self {
            signatures: Some(signatures),
            class_registry: None,
        }
    }

    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

type Renames = HashSet<*const ExprMethodCall<'static>>;

impl Rule for CreateStubOverCreateMockArg {
    fn name(&self) -> &'static str {
        "create-stub-over-create-mock-arg"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["createmock"]
    }

    /// Renames a createMock() argument when the callee is found and its
    /// parameter takes no MockObject - unless the callee is a method of the
    /// test itself that configures the parameter with expects(), keeps it or
    /// hands it on; an array
    /// item only in a test method of a class that configures no mock with
    /// expects(); and a test method's `$mock = $this->createMock(...)` when the
    /// variable is never called on, passed on to a MockObject or unknown
    /// parameter, nor aliased while mocks are configured, nor handed to the
    /// test's own method that calls on it. An argument of a called expression,
    /// e.g. `$callable(...)`, when that is a callable asking for no MockObject.
    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut renames = Renames::new();
        let tree: &Node<'a> = root;
        let callables = Callables {
            root: tree,
            context,
            signatures: self.signatures.as_deref(),
            types: OnceCell::new(),
        };
        let test_classes = TestClasses::with_class_registry(tree, self.class_registry.as_deref());
        test_classes.each(tree, &mut |class| {
            let usage = MockUsage::new(class, tree)
                .with_test_case(true)
                .with_signatures(self.signatures.as_deref())
                .with_types(Rc::clone(callables.types()));
            let has_expects = class_has_expects_call(class);
            for method in methods(class) {
                let is_test = is_test_method(method);
                let Some(body) = &method.stmt else {
                    continue;
                };
                inspect(body, &mut |node| {
                    match node {
                        // an anonymous class has its own createMock(), if any
                        Node::StmtClass(_) => return false,
                        Node::ExprMethodCall(call) => {
                            rename_arguments(&usage, node, call.args.as_deref(), &mut renames);
                        }
                        Node::ExprStaticCall(call) => {
                            rename_arguments(&usage, node, call.args.as_deref(), &mut renames);
                        }
                        Node::ExprFunctionCall(call) => callables.rename_arguments(class, method, call, &mut renames),
                        Node::ExprNew(new) => rename_arguments(&usage, node, new.args.as_deref(), &mut renames),
                        Node::ExprArrayItem(item) => {
                            if is_test
                                && !has_expects
                                && let Some(create_mock) = item.val.as_ref().and_then(create_mock_call)
                            {
                                renames.insert(address(create_mock));
                            }
                        }
                        _ => {}
                    }
                    true
                });
                if is_test {
                    rename_assigned(&usage, class, method, &mut renames);
                }
            }
        });
        if renames.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            if let Node::ExprMethodCall(call) = node
                && renames.contains(&address(call))
            {
                rename_call(arena, node, "createStub");
            }
            true
        });
        true
    }
}

fn address(call: &ExprMethodCall<'_>) -> *const ExprMethodCall<'static> {
    (call as *const ExprMethodCall<'_>).cast()
}

/// Whether a call is made on the test itself: `$this->`, `self::`,
/// `static::` or `parent::`.
fn is_own_call(target: Option<&Node<'_>>) -> bool {
    let Some(target) = target else {
        return false;
    };
    if let Some(name) = variable_name(target) {
        return name == "this";
    }
    let Node::Name(name) = target else {
        return false;
    };
    match name.parts.as_deref() {
        Some([Node::NamePart(part)]) => {
            matches!(text(part.value).to_lowercase().as_str(), "self" | "static" | "parent")
        }
        _ => false,
    }
}

fn rename_arguments(usage: &MockUsage<'_, '_>, call: &Node<'_>, arguments: Option<&[Node<'_>]>, renames: &mut Renames) {
    for (index, argument) in arguments.unwrap_or_default().iter().enumerate() {
        let Node::Argument(argument) = argument else {
            continue;
        };
        let Some(create_mock) = argument.expr.as_ref().and_then(create_mock_call) else {
            continue;
        };
        if usage.argument_needs_mock(call, index) != Some(false) {
            continue;
        }
        renames.insert(address(create_mock));
    }
}

/// Reads what a call of an expression calls, e.g. `$callable(...)`.
struct Callables<'t, 'a> {
    root: &'t Node<'a>,
    context: &'t FileContext<'a>,
    signatures: Option<&'t Collector>,
    /// The flow pass, asked on the first test class
    types: OnceCell<Rc<TypeMap>>,
}

impl<'t, 'a> Callables<'t, 'a> {
    fn types(&self) -> &Rc<TypeMap> {
        self.types.get_or_init(|| match self.signatures {
            Some(_) => self.context.types(self.root, self.signatures),
            None => self.context.file_types_alone(self.root),
        })
    }

    fn rename_arguments(
        &self,
        class: &StmtClass<'a>,
        method: &StmtClassMethod<'a>,
        call: &ExprFunctionCall<'a>,
        renames: &mut Renames,
    ) {
        // a named function can store or return the mock, e.g. array_push()
        let Some(callee) = call.function.as_ref().filter(|name| !matches!(name, Node::Name(_))) else {
            return;
        };
        let create_mocks: Vec<_> = call
            .args
            .iter()
            .flatten()
            .filter_map(|argument| match argument {
                Node::Argument(argument) => argument.expr.as_ref().and_then(create_mock_call),
                _ => None,
            })
            .collect();
        if !create_mocks.is_empty() && self.takes_stub(class, method, callee) {
            renames.extend(create_mocks.into_iter().map(address));
        }
    }

    /// Whether the callee is proven a callable that documents no MockObject. A closure of the test itself may
    /// configure the mock, so only one a call returned counts.
    fn takes_stub(&self, class: &StmtClass<'a>, method: &StmtClassMethod<'a>, callee: &Node<'a>) -> bool {
        let types = self.types();
        let Some(callee_type) = types.get(callee).filter(|callee_type| !callee_type.is_never()) else {
            return false;
        };
        let values = Values::of(self.root, Rc::clone(types));
        let value = values.get(callee).unwrap_or(callee);
        let is_returned = matches!(value, Node::ExprMethodCall(_) | Node::ExprStaticCall(_));
        let is_callable = callee_type.atoms().iter().all(|atom| match atom {
            Atom::Callable => true,
            Atom::Class(name) => is_returned && name.eq_ignore_ascii_case("Closure"),
            _ => false,
        });
        if !is_callable {
            return false;
        }
        if !is_returned {
            // e.g. a parameter of the test method
            return !documents_mock(doc_of(method));
        }
        let Some(name) = call_name(value) else {
            return false;
        };
        let receiver = match value {
            Node::ExprMethodCall(call) => call.var.as_ref(),
            Node::ExprStaticCall(call) => call.class.as_ref(),
            _ => None,
        };
        if is_own_call(receiver)
            && let Some(own_method) = localcallee::method(class, name)
        {
            return !documents_mock(doc_of(own_method));
        }
        let class_name = match value {
            Node::ExprStaticCall(_) => receiver.and_then(resolved_name).map(str::to_string),
            _ => receiver
                .and_then(|receiver| types.get(receiver))
                .and_then(|receiver| match receiver.atoms() {
                    [Atom::Class(name)] => Some(name.to_string()),
                    _ => None,
                }),
        };
        class_name
            .and_then(|class_name| self.signatures?.method(class_name.trim_start_matches('\\'), name))
            .is_none_or(|declared| !documents_mock(&declared.callable_doc))
    }
}

fn doc_of<'t>(method: &'t StmtClassMethod<'_>) -> &'t str {
    doc_comment(method_leading_token(method)).map_or("", |(_, comment)| comment)
}

fn documents_mock(doc: &str) -> bool {
    doc.to_lowercase().contains("mockobject")
}

fn rename_assigned(
    usage: &MockUsage<'_, '_>,
    class: &StmtClass<'_>,
    method: &StmtClassMethod<'_>,
    renames: &mut Renames,
) {
    let Some(Node::StmtStmtList(body)) = &method.stmt else {
        return;
    };
    for statement in body.stmts.iter().flatten() {
        let Node::StmtExpression(expression) = statement else {
            continue;
        };
        let Some(Node::ExprAssign(assign)) = &expression.expr else {
            continue;
        };
        let Some(name) = assign.var.as_ref().and_then(variable_name) else {
            continue;
        };
        let Some(create_mock) = assign.expr.as_ref().and_then(create_mock_call) else {
            continue;
        };
        if usage.is_variable_used_for_mocking(method, name) || usage.is_variable_escaping_to_alias(method, name) {
            continue;
        }
        // the mock can be configured in a helper method, e.g. $this->expectSomething($mock)
        if is_configured_in_own_method(class, method, name) {
            continue;
        }
        renames.insert(address(create_mock));
    }
}

/// Whether the variable is passed to a method of the test itself that calls a
/// method on the matching parameter; an unresolved method, a named or a
/// variadic argument counts, to be safe.
fn is_configured_in_own_method(class: &StmtClass<'_>, method: &StmtClassMethod<'_>, variable: &str) -> bool {
    let Some(body) = &method.stmt else {
        return false;
    };
    let mut configured = false;
    inspect(body, &mut |node| {
        if configured {
            return false;
        }
        let (target, arguments) = match node {
            Node::StmtClass(_) => return false,
            Node::ExprMethodCall(call) => (call.var.as_ref(), call.args.as_deref()),
            Node::ExprStaticCall(call) => (call.class.as_ref(), call.args.as_deref()),
            _ => return true,
        };
        if !is_own_call(target) {
            return true;
        }
        for (index, argument) in arguments.unwrap_or_default().iter().enumerate() {
            let Node::Argument(argument) = argument else {
                continue;
            };
            if argument.expr.as_ref().and_then(variable_name) != Some(variable) {
                continue;
            }
            if argument.name.is_some() || argument.variadic_tkn.is_some() || is_parameter_called_on(class, node, index)
            {
                configured = true;
                break;
            }
        }
        !configured
    });
    configured
}

fn is_parameter_called_on(class: &StmtClass<'_>, call: &Node<'_>, index: usize) -> bool {
    let Some(callee) = call_name(call).and_then(|name| localcallee::method(class, name)) else {
        return true;
    };
    let Some(Node::Parameter(parameter)) = callee.params.as_deref().and_then(|params| params.get(index)) else {
        return true;
    };
    if parameter.variadic_tkn.is_some() {
        return true;
    }
    let Some(parameter_name) = parameter.var.as_ref().and_then(variable_name) else {
        return true;
    };
    let Some(body) = &callee.stmt else {
        return false;
    };
    let mut called_on = false;
    inspect(body, &mut |node| {
        if let Node::ExprMethodCall(call) = node
            && call.var.as_ref().and_then(variable_name) == Some(parameter_name)
        {
            called_on = true;
        }
        !called_on
    });
    called_on
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn keeps_a_variable_mock_the_test_s_own_helper_method_configures() {
        assert_rule(
            &CreateStubOverCreateMockArg::new(),
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SkipVariableConfiguredInHelperMethod extends TestCase
{
    public function test()
    {
        $item = $this->createMock(\stdClass::class);
        $wrapper = new \ArrayObject($item);

        $this->expectSomeMethod($item);
    }

    public function testStatic()
    {
        $item = $this->createMock(\stdClass::class);
        $wrapper = new \ArrayObject($item);

        self::expectSomeMethodStatic($item);
    }

    public function testNotConfigured()
    {
        $item = $this->createMock(\stdClass::class);

        $this->useItem($item);
    }

    private function expectSomeMethod(\stdClass $item): void
    {
        $item->expects($this->once())->method('someMethod');
    }

    private static function expectSomeMethodStatic(\stdClass $item): void
    {
        $item->method('someMethod')->willReturn(true);
    }

    private function useItem(\stdClass $item): void
    {
        $wrapper = new \ArrayObject($item);
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SkipVariableConfiguredInHelperMethod extends TestCase
{
    public function test()
    {
        $item = $this->createMock(\stdClass::class);
        $wrapper = new \ArrayObject($item);

        $this->expectSomeMethod($item);
    }

    public function testStatic()
    {
        $item = $this->createMock(\stdClass::class);
        $wrapper = new \ArrayObject($item);

        self::expectSomeMethodStatic($item);
    }

    public function testNotConfigured()
    {
        $item = $this->createStub(\stdClass::class);

        $this->useItem($item);
    }

    private function expectSomeMethod(\stdClass $item): void
    {
        $item->expects($this->once())->method('someMethod');
    }

    private static function expectSomeMethodStatic(\stdClass $item): void
    {
        $item->method('someMethod')->willReturn(true);
    }

    private function useItem(\stdClass $item): void
    {
        $wrapper = new \ArrayObject($item);
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_mock_passed_to_the_test_s_own_method_while_the_class_configures_mocks() {
        assert_rule(
            &CreateStubOverCreateMockArg::new(),
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SkipArgumentStoredInProperty extends TestCase
{
    private $item;

    public function testThat()
    {
        $this->setItem($this->createMock(\stdClass::class));
        self::setItem($this->createMock(\stdClass::class));

        $this->item->expects($this->once())->method('someMethod');
    }

    private function setItem($item): void
    {
        $this->item = $item;
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SkipArgumentStoredInProperty extends TestCase
{
    private $item;

    public function testThat()
    {
        $this->setItem($this->createMock(\stdClass::class));
        self::setItem($this->createMock(\stdClass::class));

        $this->item->expects($this->once())->method('someMethod');
    }

    private function setItem($item): void
    {
        $this->item = $item;
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_mock_passed_as_variadic_or_pushed_to_a_property_in_the_test_s_own_method() {
        let source = r#"<?php
use PHPUnit\Framework\TestCase;

final class SkipKeptInHelperMethod extends TestCase
{
    private array $items = [];

    public function test()
    {
        $this->expectAll($this->createMock(Item::class));
        $this->addItem($this->createMock(Item::class));
    }

    private function expectAll(Item ...$items): void
    {
        foreach ($items as $item) {
            $item->expects($this->once())->method('run');
        }
    }

    private function addItem(Item $item): void
    {
        array_push($this->items, $item);
    }
}"#;
        assert_rule(&CreateStubOverCreateMockArg::new(), source, source);
    }

    #[test]
    fn keeps_an_array_item_inside_an_anonymous_class() {
        assert_rule(
            &CreateStubOverCreateMockArg::new(),
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SkipArrayItemInAnonymousClass extends TestCase
{
    public function testThat()
    {
        $factory = new class {
            public function build(): array
            {
                return [$this->createMock('item')];
            }

            private function createMock(string $name): string
            {
                return $name;
            }
        };
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SkipArrayItemInAnonymousClass extends TestCase
{
    public function testThat()
    {
        $factory = new class {
            public function build(): array
            {
                return [$this->createMock('item')];
            }

            private function createMock(string $name): string
            {
                return $name;
            }
        };
    }
}"#,
        );
    }

    #[test]
    fn renames_a_mock_listed_in_an_array() {
        assert_rule(
            &CreateStubOverCreateMockArg::new(),
            r#"<?php
use PHPUnit\Framework\TestCase;

final class HandleArrayItem extends TestCase
{
    public function testThat()
    {
        $items = [
            $this->createMock(\stdClass::class),
        ];
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;

final class HandleArrayItem extends TestCase
{
    public function testThat()
    {
        $items = [
            $this->createStub(\stdClass::class),
        ];
    }
}"#,
        );
    }

    #[test]
    fn skips_a_mock_assigned_to_a_variable_put_in_an_array() {
        let source = r#"<?php
use PHPUnit\Framework\TestCase;

final class SkipAssignedVariableMultipleTimesInArray extends TestCase
{
    public function testThat()
    {
        $itemMock = $this->createMock(\stdClass::class);

        $items = [
            $itemMock
        ];

        $anotherValue = new \stdClass($itemMock);
    }
}"#;
        assert_rule(&CreateStubOverCreateMockArg::new(), source, source);
    }

    #[test]
    fn renames_a_mock_passed_to_an_untyped_parameter_of_the_test_class() {
        assert_rule(
            &CreateStubOverCreateMockArg::new(),
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    public function test()
    {
        $this->someMethod($this->createMock(SomeClass::class));
    }

    private function someMethod($someClass)
    {
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    public function test()
    {
        $this->someMethod($this->createStub(SomeClass::class));
    }

    private function someMethod($someClass)
    {
    }
}"#,
        );
    }

    #[test]
    fn skips_a_mock_passed_to_a_mockobject_parameter() {
        assert_rule(
            &CreateStubOverCreateMockArg::new(),
            r#"<?php
use PHPUnit\Framework\MockObject\MockObject;
use PHPUnit\Framework\TestCase;

final class SomeMockHelper
{
    public function __construct(MockObject $mock)
    {
    }
}

class SkipAsArgumentWithMockObjectType extends TestCase
{
    public function testFoo(): void
    {
        new SomeMockHelper($this->createMock(\DateTime::class));
    }
}"#,
            r#"<?php
use PHPUnit\Framework\MockObject\MockObject;
use PHPUnit\Framework\TestCase;

final class SomeMockHelper
{
    public function __construct(MockObject $mock)
    {
    }
}

class SkipAsArgumentWithMockObjectType extends TestCase
{
    public function testFoo(): void
    {
        new SomeMockHelper($this->createMock(\DateTime::class));
    }
}"#,
        );
    }

    #[test]
    fn skips_a_mock_passed_to_a_method_it_cannot_resolve() {
        assert_rule(
            &CreateStubOverCreateMockArg::new(),
            r#"<?php
use PHPUnit\Framework\TestCase;

class SomeFileWithMocks extends TestCase
{
    public function testThat()
    {
        $anyClass = new AnyClass();
        $anyClass->run($this->createMock(\stdClass::class));
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;

class SomeFileWithMocks extends TestCase
{
    public function testThat()
    {
        $anyClass = new AnyClass();
        $anyClass->run($this->createMock(\stdClass::class));
    }
}"#,
        );
    }

    #[test]
    fn skips_a_mock_assigned_to_a_property() {
        assert_rule(
            &CreateStubOverCreateMockArg::new(),
            r#"<?php
use PHPUnit\Framework\MockObject\MockObject;
use PHPUnit\Framework\TestCase;

final class SkipPropertyFetch extends TestCase
{
    private MockObject $item;

    public function testThat()
    {
        $this->item = $this->createMock(\stdClass::class);
    }
}"#,
            r#"<?php
use PHPUnit\Framework\MockObject\MockObject;
use PHPUnit\Framework\TestCase;

final class SkipPropertyFetch extends TestCase
{
    private MockObject $item;

    public function testThat()
    {
        $this->item = $this->createMock(\stdClass::class);
    }
}"#,
        );
    }

    #[test]
    fn skips_a_mock_variable_that_is_configured() {
        assert_rule(
            &CreateStubOverCreateMockArg::new(),
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    public function testThat()
    {
        $mock = $this->createMock(\stdClass::class);
        $mock->expects($this->once())->method('run');
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    public function testThat()
    {
        $mock = $this->createMock(\stdClass::class);
        $mock->expects($this->once())->method('run');
    }
}"#,
        );
    }

    #[test]
    fn skips_array_items_in_a_class_that_configures_mocks_with_expects() {
        assert_rule(
            &CreateStubOverCreateMockArg::new(),
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    public function testThat()
    {
        $items = [$this->createMock(\stdClass::class)];
        $this->configure($items);
    }

    private function configure(array $items)
    {
        $items[0]->expects($this->once())->method('run');
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    public function testThat()
    {
        $items = [$this->createMock(\stdClass::class)];
        $this->configure($items);
    }

    private function configure(array $items)
    {
        $items[0]->expects($this->once())->method('run');
    }
}"#,
        );
    }

    #[test]
    fn renames_with_signatures() {
        let callees = r#"<?php
namespace App;
final class Runner
{
    public function run(...$values) {}
    public static function staticRun(...$values) {}
    public static function mocked(\PHPUnit\Framework\MockObject\MockObject $mock) {}
}"#;
        let source = r#"<?php
use App\Runner;
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        Runner::staticRun($this->createMock(\stdClass::class));
        Runner::mocked($this->createMock(\stdClass::class));
        $runner = new Runner();
        $runner->run($this->createMock(\stdClass::class));
    }
}"#;
        let expected = r#"<?php
use App\Runner;
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        Runner::staticRun($this->createStub(\stdClass::class));
        Runner::mocked($this->createMock(\stdClass::class));
        $runner = new Runner();
        $runner->run($this->createStub(\stdClass::class));
    }
}"#;
        let mut signatures = Collector::new();
        for code in [callees, source] {
            rustor_base::testing::with_root(code, |_, root| signatures.collect(root));
        }
        assert_rule(
            &CreateStubOverCreateMockArg::with_collector(Arc::new(signatures)),
            source,
            expected,
        );
    }

    #[test]
    fn renames_a_constructor_argument_with_signatures() {
        let callees = r#"<?php
namespace App;
final class Validator
{
    public function __construct(Config $config, Repository $repository) {}
}
final class MockedValidator
{
    public function __construct(\PHPUnit\Framework\MockObject\MockObject $repository) {}
}"#;
        let source = r#"<?php
use App\MockedValidator;
use App\Validator;
final class ValidatorTest extends \PHPUnit\Framework\TestCase
{
    protected function createValidator(): Validator
    {
        new MockedValidator($this->createMock(Repository::class));

        return new Validator($this->createStub(Config::class), $this->createMock(Repository::class));
    }
}"#;
        let expected = r#"<?php
use App\MockedValidator;
use App\Validator;
final class ValidatorTest extends \PHPUnit\Framework\TestCase
{
    protected function createValidator(): Validator
    {
        new MockedValidator($this->createMock(Repository::class));

        return new Validator($this->createStub(Config::class), $this->createStub(Repository::class));
    }
}"#;
        let mut signatures = Collector::new();
        for code in [callees, source] {
            rustor_base::testing::with_root(code, |_, root| signatures.collect(root));
        }
        assert_rule(
            &CreateStubOverCreateMockArg::with_collector(Arc::new(signatures)),
            source,
            expected,
        );
    }

    #[test]
    fn renames_a_mock_passed_to_a_callable() {
        let source = r#"<?php
use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    public function test()
    {
        $callable = $this->createCallable();

        $this->assertTrue($callable($this->createMock(\stdClass::class)));
    }

    public function testClosure()
    {
        $closure = self::createClosure();
        $closure($this->createMock(\stdClass::class));
    }

    private function createCallable(): callable
    {
        return static fn (object $object): bool => $object instanceof \stdClass;
    }

    private static function createClosure(): \Closure
    {
        return static fn (object $object): bool => $object instanceof \stdClass;
    }
}"#;
        assert_rule(
            &CreateStubOverCreateMockArg::new(),
            source,
            &source.replace("createMock", "createStub"),
        );
    }

    #[test]
    fn skips_a_mock_passed_to_a_callable_that_can_configure_it() {
        let source = r#"<?php
use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    public function testClosure()
    {
        $configure = function ($mock) {
            $mock->expects($this->once())->method('format');
        };

        $configure($this->createMock(\DateTime::class));
    }

    public function testMockObjectParameter()
    {
        $configure = $this->createConfigurator();
        $configure($this->createMock(\DateTime::class));
    }

    public function testNamedFunction()
    {
        $mocks = [];
        array_push($mocks, $this->createMock(\DateTime::class));

        $mocks[0]->expects($this->once())->method('format');
    }

    /**
     * @return callable(\PHPUnit\Framework\MockObject\MockObject): void
     */
    private function createConfigurator(): callable
    {
        return static function (\PHPUnit\Framework\MockObject\MockObject $mock): void {
            $mock->expects(self::once())->method('format');
        };
    }
}"#;
        assert_rule(&CreateStubOverCreateMockArg::new(), source, source);
    }

    #[test]
    fn renames_a_mock_passed_to_a_callable_of_another_class() {
        let callees = r#"<?php
namespace App;
final class Query
{
    public static function type(string $class): callable {}
    /** @return callable(\PHPUnit\Framework\MockObject\MockObject): void */
    public static function mocked(): callable {}
}"#;
        let source = r#"<?php
use App\Query;
final class QueryTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $test = Query::type(\stdClass::class);
        $test($this->createMock(\stdClass::class));
        $mocked = Query::mocked();
        $mocked($this->createMock(\DateTime::class));
    }
}"#;
        let expected = source.replace("createMock(\\stdClass", "createStub(\\stdClass");
        let mut signatures = Collector::new();
        for code in [callees, source] {
            rustor_base::testing::with_root(code, |_, root| signatures.collect(root));
        }
        assert_rule(
            &CreateStubOverCreateMockArg::with_collector(Arc::new(signatures)),
            source,
            &expected,
        );
    }

    #[test]
    fn keeps_a_mock_variable_with_a_return_value_only() {
        // can be turned into a mock with expects() instead
        let source = r#"<?php
use PHPUnit\Framework\TestCase;

final class SkipReturnValueOnly extends TestCase
{
    public function test()
    {
        $mock = $this->createMock(\DateTime::class);
        $mock->method('format')->willReturn('now');

        $this->formatDate($mock);
    }

    private function formatDate(\DateTime $dateTime): string
    {
        return $dateTime->format('Y');
    }
}"#;
        assert_rule(&CreateStubOverCreateMockArg::new(), source, source);
    }

    #[test]
    fn renames_mocks_a_configured_method_returns_and_receivers_of_a_proven_class() {
        let source = r#"<?php
use PHPUnit\Framework\TestCase;

final class Request
{
    public function setSession(\stdClass $session): void {}
}

final class SomeTest extends TestCase
{
    public function test()
    {
        $user = $this->createMock(\ArrayObject::class);
        $token = $this->createMock(\DateTime::class);
        $token->expects($this->once())->method('getUser')->willReturn($user);
        $token->expects($this->once())->method('format')->willReturn($this->createMock(\stdClass::class));

        $request = $this->makeRequest();
        $request->setSession($this->createMock(\stdClass::class));

        $passedOn = new Request();
        $passedOn->setSession($this->createMock(\stdClass::class));
        $this->handle($passedOn, $this->createMock(\stdClass::class));
        $this->keepOn($this->createMock(\SplStack::class));
        $this->storeOn(item: $this->createMock(\SplQueue::class));
    }

    private function makeRequest(): Request
    {
        return new Request();
    }

    private function handle(Request $request, \stdClass $session): void
    {
        $request->setSession($session);
    }

    private function keepOn(\SplStack $stack): void
    {
        $this->configure($stack);
    }

    private function storeOn($name = null, $item = null): void
    {
        $this->item = $item ?? new \SplQueue();
    }

    private function configure(\SplStack $stack): void
    {
        $stack->expects($this->once())->method('push');
    }
}"#;
        let expected = source
            .replace("createMock(\\ArrayObject", "createStub(\\ArrayObject")
            .replace("createMock(\\stdClass", "createStub(\\stdClass");
        let mut signatures = Collector::new();
        rustor_base::testing::with_root(source, |_, root| signatures.collect(root));
        let rule = CreateStubOverCreateMockArg::with_collector(Arc::new(signatures));
        assert_rule(&rule, source, &expected);
    }
}
