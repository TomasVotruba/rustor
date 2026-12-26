//! Types the parameters of a closure or arrow function passed to
//! `willReturnCallback()` or `with($this->callback())` after the mocked
//! method's declared ones, and a willReturnCallback() one's return type after
//! the method's return type.
//!
//! The callback's return value becomes the mock's, which coerces scalars
//! outside strict_types; in a strict_types file a scalar return type is only
//! added when every returned value is a literal of it. A closure that can
//! fall through its last statement gets no return type. A with() callback
//! answers a bool match, so it gets no return type.
//!
//! Unlike in Rector, a closure returning a literal `null` the type does not
//! take gets none, nor one whose values never give a member of the type.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Arena, ExprMethodCall, Node};
use php_parser::version::Version;
use php_parser::{Config, parse};

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::{Collector, LiteralKind, Method, Type};
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::literalvalue;
use rustor_base::rule::internal::localcallee::{is_this, strict_types};
use rustor_base::rule::internal::methodreturn::last_always_terminates;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, leading_token, set_leading_trivia};
use rustor_base::rule::internal::phpunit::{TestClasses, mocked_method};
use rustor_base::rule::internal::tokens;

const COERCIBLE_SCALARS: [&str; 4] = ["int", "float", "string", "bool"];

/// Types mock callbacks after the mocked method's signature.
#[derive(Default)]
pub struct TypeWillReturnCallableArrowFunction {
    signatures: Option<Arc<Collector>>,
    class_registry: Option<Arc<Registry>>,
}

impl TypeWillReturnCallableArrowFunction {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves mocked classes other files declare.
    pub fn with_collector(signatures: Arc<Collector>) -> Self {
        Self {
            signatures: Some(signatures),
            class_registry: None,
        }
    }

    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

/// The types to add to one callback: parameter index with type source, and
/// the return type source.
#[derive(Default)]
struct Plan {
    params: std::vec::Vec<(usize, String)>,
    return_type: Option<String>,
}

impl Rule for TypeWillReturnCallableArrowFunction {
    fn name(&self) -> &'static str {
        "type-will-return-callable-arrow-function"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["callback"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let local;
        let signatures = match &self.signatures {
            Some(signatures) => &**signatures,
            None => {
                let mut collector = Collector::new();
                collector.collect(root);
                local = collector;
                &local
            }
        };
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let strict = strict_types(root);
        let mut plans: HashMap<*const ExprMethodCall<'static>, Plan> = HashMap::new();
        inspect(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            if !test_classes.is_test_case(class) {
                return true;
            }
            for statement in class.stmts.iter().flatten() {
                let Node::StmtClassMethod(method) = statement else {
                    continue;
                };
                let Some(body) = &method.stmt else {
                    continue;
                };
                inspect(body, &mut |child| {
                    let Node::ExprMethodCall(call) = child else {
                        return true;
                    };
                    let Some((function, returns_value)) = inner_function(call) else {
                        return true;
                    };
                    let Some(Node::ExprMethodCall(mocked_call)) = &call.var else {
                        return true;
                    };
                    let Some(mocked) = mocked_method(mocked_call, method, class, Some(signatures)) else {
                        return true;
                    };
                    let plan = Plan {
                        params: parameter_types(function, mocked),
                        return_type: returns_value.then(|| return_type(function, mocked, strict)).flatten(),
                    };
                    plans.insert(address(call), plan);
                    true
                });
            }
            true
        });
        if plans.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::ExprMethodCall(call) = node
                && let Some(plan) = plans.get(&address(call))
                && let Some(function) = inner_function_mut(call)
            {
                changed |= apply_plan(arena, function, plan);
            }
            true
        });
        changed
    }
}

fn address(call: &ExprMethodCall<'_>) -> *const ExprMethodCall<'static> {
    (call as *const ExprMethodCall<'_>).cast()
}

/// The callback of `->willReturnCallback(fn)` or `->with($this->callback(fn))`,
/// and whether its value is the mocked method's return value.
fn inner_function<'t, 'a>(call: &'t ExprMethodCall<'a>) -> Option<(&'t Node<'a>, bool)> {
    let name = identifier_name(call.method.as_ref())?.to_lowercase();
    let argument = first_argument(call)?;
    let (function, returns_value) = match name.as_str() {
        "willreturncallback" => (argument, true),
        "with" => {
            let Node::ExprMethodCall(callback) = argument else {
                return None;
            };
            if !is_this(callback.var.as_ref())
                || !identifier_name(callback.method.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("callback"))
            {
                return None;
            }
            (first_argument(callback)?, false)
        }
        _ => return None,
    };
    matches!(function, Node::ExprClosure(_) | Node::ExprArrowFunction(_)).then_some((function, returns_value))
}

fn first_argument<'t, 'a>(call: &'t ExprMethodCall<'a>) -> Option<&'t Node<'a>> {
    let Some(Node::Argument(argument)) = call.args.as_deref().unwrap_or_default().first() else {
        return None;
    };
    if argument.name.is_some() || argument.variadic_tkn.is_some() || argument.placeholder_tkn.is_some() {
        return None;
    }
    argument.expr.as_ref()
}

/// The callback node [`inner_function`] found, to change.
fn inner_function_mut<'t, 'a>(call: &'t mut ExprMethodCall<'a>) -> Option<&'t mut Node<'a>> {
    let with = identifier_name(call.method.as_ref())?.eq_ignore_ascii_case("with");
    let argument = first_argument_mut(call)?;
    if !with {
        return Some(argument);
    }
    let Node::ExprMethodCall(callback) = argument else {
        return None;
    };
    first_argument_mut(callback)
}

fn first_argument_mut<'t, 'a>(call: &'t mut ExprMethodCall<'a>) -> Option<&'t mut Node<'a>> {
    let Some(Node::Argument(argument)) = call.args.as_mut().and_then(|args| args.first_mut()) else {
        return None;
    };
    argument.expr.as_mut()
}

fn function_params<'t, 'a>(function: &'t Node<'a>) -> &'t [Node<'a>] {
    match function {
        Node::ExprClosure(closure) => closure.params.as_deref().unwrap_or_default(),
        Node::ExprArrowFunction(arrow) => arrow.params.as_deref().unwrap_or_default(),
        _ => &[],
    }
}

fn parameter_types(function: &Node<'_>, mocked: &Method) -> std::vec::Vec<(usize, String)> {
    let mut types = std::vec::Vec::new();
    for (index, parameter) in function_params(function).iter().enumerate() {
        let Node::Parameter(parameter) = parameter else {
            continue;
        };
        if parameter.r#type.is_some()
            || parameter.variadic_tkn.is_some()
            || parameter.default_value.is_some()
            || index >= mocked.params.len()
        {
            continue;
        }
        let declared = &mocked.params[index];
        if declared.variadic || declared.by_reference || !is_portable(&declared.r#type) {
            continue;
        }
        // `Foo $x = null` takes null although its type reads `Foo`
        if declared.has_default && declared.default.kind == LiteralKind::Null && !allows_null(&declared.r#type) {
            continue;
        }
        types.push((index, declared.r#type.source.clone()));
    }
    types
}

fn return_type(function: &Node<'_>, mocked: &Method, strict: bool) -> Option<String> {
    let declared = &mocked.return_type;
    if !is_portable(declared) {
        return None;
    }
    let lower = declared.text.to_lowercase();
    if lower == "never" {
        return None;
    }
    let returned = match function {
        Node::ExprClosure(closure) => {
            // a body that can fall through returns an implicit null no return type takes
            if closure.return_type.is_some() || (lower != "void" && !last_always_terminates(closure.stmts.as_deref())) {
                return None;
            }
            returned_values(closure.stmts.as_deref().unwrap_or_default())?
        }
        Node::ExprArrowFunction(arrow) => {
            if arrow.return_type.is_some() || lower == "void" {
                return None;
            }
            arrow.expr.iter().collect()
        }
        _ => return None,
    };
    if lower == "void" && !returned.is_empty() {
        return None;
    }
    if lower != "void" && !values_match(&returned, &lower) {
        return None;
    }
    if strict && !literals_fit(&returned, &declared.text) {
        return None;
    }
    Some(declared.source.clone())
}

/// Adds the planned types, telling whether any was added.
fn apply_plan<'a>(arena: &'a Arena, function: &mut Node<'a>, plan: &Plan) -> bool {
    let mut changed = false;
    let mut params = match function {
        Node::ExprClosure(closure) => closure.params.as_mut(),
        Node::ExprArrowFunction(arrow) => arrow.params.as_mut(),
        _ => None,
    };
    for (index, source) in &plan.params {
        let Some(parameter) = params.as_ref().and_then(|params| params.get(*index)) else {
            continue;
        };
        let Some(mut type_node) = parse_type(arena, source) else {
            continue;
        };
        let Some(leading) = leading_token(parameter) else {
            continue;
        };
        set_leading_trivia(arena, &mut type_node, leading.free_floating);
        let Some(parameter) = params.as_mut().and_then(|params| params.get_mut(*index)) else {
            continue;
        };
        set_leading_trivia(arena, parameter, tokens::whitespace(arena, " "));
        changed = true;
        if let Node::Parameter(parameter) = parameter {
            parameter.r#type = Some(type_node);
        }
    }
    let Some(source) = &plan.return_type else {
        return changed;
    };
    let Some(mut type_node) = parse_type(arena, source) else {
        return changed;
    };
    set_leading_trivia(arena, &mut type_node, tokens::whitespace(arena, " "));
    match function {
        Node::ExprClosure(closure) => closure.return_type = Some(type_node),
        Node::ExprArrowFunction(arrow) => arrow.return_type = Some(type_node),
        _ => return changed,
    }
    true
}

/// What the closure body returns, outside nested functions; none when a bare
/// `return;` is found.
fn returned_values<'t, 'a>(statements: &'t [Node<'a>]) -> Option<std::vec::Vec<&'t Node<'a>>> {
    let mut returned = std::vec::Vec::new();
    let mut ok = true;
    for statement in statements {
        inspect(statement, &mut |node| match node {
            Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => false,
            Node::StmtReturn(statement) => {
                match &statement.expr {
                    Some(expr) => returned.push(expr),
                    None => ok = false,
                }
                true
            }
            _ => true,
        });
    }
    ok.then_some(returned)
}

/// Whether the type takes every literal `null` returned and, where the kind of
/// every value is known, whether each member of the type is returned.
fn values_match(returned: &[&Node<'_>], lower_type: &str) -> bool {
    let mut members: HashSet<&str> = lower_type.trim_start_matches('?').split('|').map(member_kind).collect();
    if lower_type.starts_with('?') {
        members.insert("null");
    }
    let kinds: std::vec::Vec<Option<&str>> = returned.iter().map(|expr| value_kind(expr)).collect();
    if kinds.contains(&Some("null")) && !members.contains("null") {
        return false;
    }
    // one plain type is as narrow as the mocked method allows
    members.len() < 2 || kinds.contains(&None) || members.iter().all(|member| kinds.contains(&Some(member)))
}

/// The kind of a type member, `object` for every class name.
fn member_kind(member: &str) -> &str {
    match member {
        "int" | "float" | "string" | "bool" | "array" | "null" | "iterable" | "callable" => member,
        "true" | "false" => "bool",
        _ => "object",
    }
}

/// The kind of a value told by its syntax alone.
fn value_kind(expr: &Node<'_>) -> Option<&'static str> {
    match expr {
        Node::ExprNew(_) => return Some("object"),
        Node::ExprArray(_) => return Some("array"),
        _ => {}
    }
    let value = literalvalue::from_expr(expr)?;
    match value.key.as_str() {
        "n" => Some("null"),
        key if key.starts_with("b:") => Some("bool"),
        key if key.starts_with("i:") => Some("int"),
        key if key.starts_with("d:") => Some("float"),
        key if key.starts_with("s:") => Some("string"),
        _ => None,
    }
}

/// Whether strict_types lets the returned values through the declared type as
/// they are: no scalar member is declared, or every value is a literal a member
/// takes without coercion.
fn literals_fit(returned: &[&Node<'_>], type_text: &str) -> bool {
    let lower = type_text.to_lowercase();
    let mut members: HashSet<&str> = lower.strip_prefix('?').unwrap_or(&lower).split('|').collect();
    let has_scalar = members.iter().any(|member| COERCIBLE_SCALARS.contains(member));
    if type_text.starts_with('?') {
        members.insert("null");
    }
    if !has_scalar || members.contains("mixed") {
        return true;
    }
    returned.iter().all(|expr| {
        let Some(value) = literalvalue::from_expr(expr) else {
            return false;
        };
        let key = value.key.as_str();
        if key.starts_with("i:") {
            members.contains("int") || members.contains("float")
        } else if key.starts_with("d:") {
            members.contains("float")
        } else if key.starts_with("s:") {
            members.contains("string")
        } else if key == "b:1" {
            members.contains("bool") || members.contains("true")
        } else if key == "b:0" {
            members.contains("bool") || members.contains("false")
        } else {
            key == "n" && members.contains("null")
        }
    })
}

/// A declared type worth copying that reads the same in the test file:
/// present, not mixed, naming no static.
fn is_portable(declared: &Type) -> bool {
    if declared.source.is_empty() || declared.source.eq_ignore_ascii_case("mixed") {
        return false;
    }
    !declared
        .source
        .to_lowercase()
        .split(|character| "?|&()".contains(character))
        .any(|member| member == "static")
}

fn allows_null(declared: &Type) -> bool {
    let lower = declared.text.to_lowercase();
    lower.starts_with('?') || lower == "mixed" || format!("|{lower}|").contains("|null|")
}

/// A fresh type node built from its source text.
fn parse_type<'a>(arena: &'a Arena, source: &str) -> Option<Node<'a>> {
    let code = arena.alloc_str(&format!("<?php function f({source} $x) {{}}"));
    let config = Config {
        version: Some(Version::new(8, 4)),
    };
    let parsed = parse(arena, code.as_bytes(), config).ok()?;
    if !parsed.errors.is_empty() {
        return None;
    }
    let Some(Node::Root(root)) = parsed.root else {
        return None;
    };
    let [Node::StmtFunction(function)] = root.stmts.as_deref_mut()? else {
        return None;
    };
    let [Node::Parameter(parameter)] = function.params.as_deref_mut()? else {
        return None;
    };
    let mut type_node = parameter.r#type.take()?;
    set_leading_trivia(arena, &mut type_node, None);
    Some(type_node)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn types_a_willreturncallback_arrow_function() {
        assert_rule(
            &TypeWillReturnCallableArrowFunction::new(),
            r#"<?php
namespace App;
class SomeMockedClass
{
    public function someMethod(string $name): int
    {
        return 100;
    }

    public function nativeObject(object $object): ?Item
    {
        return null;
    }
}
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($value): void
    {
        $this->createMock(SomeMockedClass::class)
            ->expects($this->any())
            ->method('someMethod')
            ->willReturnCallback(fn ($name) => $value);
        $mock = $this->createMock(SomeMockedClass::class);
        $mock->method('nativeObject')->willReturnCallback(function ($object) {
            return $object->item;
        });
    }
}"#,
            r#"<?php
namespace App;
class SomeMockedClass
{
    public function someMethod(string $name): int
    {
        return 100;
    }

    public function nativeObject(object $object): ?Item
    {
        return null;
    }
}
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($value): void
    {
        $this->createMock(SomeMockedClass::class)
            ->expects($this->any())
            ->method('someMethod')
            ->willReturnCallback(fn (string $name): int => $value);
        $mock = $this->createMock(SomeMockedClass::class);
        $mock->method('nativeObject')->willReturnCallback(function (object $object): ?\App\Item {
            return $object->item;
        });
    }
}"#,
        );
    }

    /// doctrine/orm#12854: the mock comes from a helper method.
    #[test]
    fn types_a_mock_a_helper_method_returns() {
        let source = r#"<?php
use PHPUnit\Framework\MockObject\MockObject;
class Connection
{
    public function quote(string $value): string
    {
        return $value;
    }
}
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test(): void
    {
        $connection = $this->getMockConnection();
        $connection->method('quote')->willReturnCallback(static fn ($value): string => $value);
        $other = $this->getConnection();
        $other->method('quote')->willReturnCallback(static fn ($other): string => $other);
    }

    private function getMockConnection(): Connection&MockObject
    {
        return $this->createMock(Connection::class);
    }

    private function getConnection(): Connection
    {
        return $this->createMock(Connection::class);
    }
}"#;
        assert_rule(
            &TypeWillReturnCallableArrowFunction::new(),
            source,
            &source.replace("fn ($value)", "fn (string $value)"),
        );
    }

    /// api-platform/core#9098: a null of a mapped object, and a union only one member of which is returned.
    #[test]
    fn keeps_a_return_type_the_values_do_not_match() {
        let source = r#"<?php
interface Provider
{
    public function provide(string $name): object|array|null;
    public function map(string $name): object;
    public function find(string $name): ?Item;
}
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($source, $target): void
    {
        $mock = $this->createMock(Provider::class);
        $mock->method('map')->willReturnCallback(function (string $name) use ($source, $target) {
            if ($name === $source) {
                return $target;
            }

            return null;
        });
        $mock->method('map')->willReturnCallback(fn (string $name) => null);
        $mock->method('provide')->willReturnCallback(fn (string $name) => new Item());
        $mock->method('find')->willReturnCallback(fn (string $name) => new Item());
    }
}"#;
        assert_rule(&TypeWillReturnCallableArrowFunction::new(), source, source);
    }

    #[test]
    fn types_a_return_type_the_values_match() {
        let source = r#"<?php
interface Provider
{
    public function provide(string $name): object|array|null;
    public function map(string $name): object;
    public function find(string $name): ?Item;
}
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($value): void
    {
        $mock = $this->createMock(Provider::class);
        $mock->method('map')->willReturnCallback(fn (string $name) => new Item());
        $mock->method('provide')->willReturnCallback(fn (string $name) => $value);
        $mock->method('find')->willReturnCallback(function (string $name) {
            if ($name === 'none') {
                return null;
            }

            return new Item();
        });
    }
}"#;
        let expected = source
            .replace(
                "fn (string $name) => new Item()",
                "fn (string $name): object => new Item()",
            )
            .replace(
                "fn (string $name) => $value",
                "fn (string $name): object|array|null => $value",
            )
            .replace("function (string $name) {", "function (string $name): ?\\Item {");
        assert_rule(&TypeWillReturnCallableArrowFunction::new(), source, &expected);
    }

    #[test]
    fn types_only_the_parameters_of_a_with_callback() {
        assert_rule(
            &TypeWillReturnCallableArrowFunction::new(),
            r#"<?php
class SomeMockedClass
{
    public function someMethod(string $name): int
    {
        return 100;
    }
}
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($value): void
    {
        $this->createMock(SomeMockedClass::class)
            ->method('someMethod')
            ->with($this->callback(fn ($name) => $value));
    }
}"#,
            r#"<?php
class SomeMockedClass
{
    public function someMethod(string $name): int
    {
        return 100;
    }
}
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($value): void
    {
        $this->createMock(SomeMockedClass::class)
            ->method('someMethod')
            ->with($this->callback(fn (string $name) => $value));
    }
}"#,
        );
    }

    #[test]
    fn types_a_scalar_return_in_strict_types_only_for_literals() {
        assert_rule(
            &TypeWillReturnCallableArrowFunction::new(),
            r#"<?php
declare(strict_types=1);
class SomeMockedClass
{
    public function count(string $name): int
    {
        return 100;
    }
}
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($value): void
    {
        $mock = $this->createMock(SomeMockedClass::class);
        $mock->method('count')->willReturnCallback(fn ($name) => $value);
        $mock->method('count')->willReturnCallback(fn ($name) => 5);
    }
}"#,
            r#"<?php
declare(strict_types=1);
class SomeMockedClass
{
    public function count(string $name): int
    {
        return 100;
    }
}
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($value): void
    {
        $mock = $this->createMock(SomeMockedClass::class);
        $mock->method('count')->willReturnCallback(fn (string $name) => $value);
        $mock->method('count')->willReturnCallback(fn (string $name): int => 5);
    }
}"#,
        );
    }

    #[test]
    fn keeps_typed_callbacks_static_returns_and_unknown_mocks() {
        assert_rule(
            &TypeWillReturnCallableArrowFunction::new(),
            r#"<?php
class SomeMockedClass
{
    public function add(string $name): static
    {
        return $this;
    }
}
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($value): void
    {
        $mock = $this->createMock(SomeMockedClass::class);
        $mock->method('add')->willReturnCallback(fn (string $name) => $mock);
        $this->createMock(Unknown::class)->method('add')->willReturnCallback(fn ($name) => $value);
    }
}"#,
            r#"<?php
class SomeMockedClass
{
    public function add(string $name): static
    {
        return $this;
    }
}
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($value): void
    {
        $mock = $this->createMock(SomeMockedClass::class);
        $mock->method('add')->willReturnCallback(fn (string $name) => $mock);
        $this->createMock(Unknown::class)->method('add')->willReturnCallback(fn ($name) => $value);
    }
}"#,
        );
    }

    #[test]
    fn skips_the_return_type_of_a_closure_that_falls_through() {
        assert_rule(
            &TypeWillReturnCallableArrowFunction::new(),
            r#"<?php
class SomeMockedClass
{
    public function find(string $name): ?Item
    {
        return null;
    }
}
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($item): void
    {
        $mock = $this->createMock(SomeMockedClass::class);
        $mock->method('find')->willReturnCallback(function ($name) use ($item) {
            if ('first' === $name) {
                return $item;
            }
        });
        $mock->method('find')->willReturnCallback(function ($name) use ($item) {
            if ('first' === $name) {
                return $item;
            }

            throw new \LogicException();
        });
    }
}"#,
            r#"<?php
class SomeMockedClass
{
    public function find(string $name): ?Item
    {
        return null;
    }
}
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($item): void
    {
        $mock = $this->createMock(SomeMockedClass::class);
        $mock->method('find')->willReturnCallback(function (string $name) use ($item) {
            if ('first' === $name) {
                return $item;
            }
        });
        $mock->method('find')->willReturnCallback(function (string $name) use ($item): ?\Item {
            if ('first' === $name) {
                return $item;
            }

            throw new \LogicException();
        });
    }
}"#,
        );
    }
}
