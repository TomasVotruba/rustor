//! Turns assertEquals() into the stricter assertSame() when both values are
//! proven of the same scalar type, so the loose comparison can never have
//! mattered; assertNotEquals() is left alone, as assertNotSame() is a weaker
//! check, e.g. it passes on '' and null. Arrays qualify when
//! both are literals with the same keys in the same order and scalar values of
//! matching types. An enum case expected value qualifies whatever it meets; a
//! class constant, of this file or another, is typed by its literal value, and
//! a method or static call by the native return type its class declares. A
//! bool or null literal, a numeric string, and an unknown value are declined, a
//! nullable one unless it meets a truthy literal, as are calls in a class that is no test case, like an anonymous one.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Attributes, ExprArray, ExprClassConstFetch, Node};
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};
use php_parser::visitor::walk::for_each_child;

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::boolexpr;
use rustor_base::rule::internal::callarg::string_value;
use rustor_base::rule::internal::flow::Kind;
use rustor_base::rule::internal::flow::{Atom, TypeMap};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::localvalue::{Values, sole_definition};
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::phpunit::{TestClasses, call_name, call_positional_arguments, rename_call};
use rustor_base::rule::internal::scope::{self, Scope};
use rustor_base::rule::internal::types::Types;

/// What a class constant of another file holds: only literals and enum cases
/// keep their meaning away from their file.
#[derive(Clone, Copy, Debug)]
enum ProjectConstant {
    Literal(Kind),
    EnumCase,
}

/// Records project-wide the class constants and enum cases of every
/// class-like, so a constant fetched from another file can be typed.
#[derive(Debug, Default)]
pub struct ConstantCollector {
    /// `class::NAME`, the class lowercased
    constants: HashMap<String, ProjectConstant>,
    /// The declaration count per lowercased class
    seen: HashMap<String, usize>,
}

impl ConstantCollector {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records the constants of every named class-like declared under root,
    /// its names resolved.
    pub fn collect(&mut self, root: &Node<'_>) {
        inspect(root, &mut |node| {
            if let Some(name) = class_like_attributes(node).and_then(attributes_resolved_name) {
                *self.seen.entry(class_key(name)).or_default() += 1;
            }
            true
        });
        for (key, value) in class_constants(root) {
            let constant = match value {
                Node::StmtEnumCase(_) => ProjectConstant::EnumCase,
                Node::ScalarString(_) => ProjectConstant::Literal(Kind::String),
                Node::ScalarLnumber(_) => ProjectConstant::Literal(Kind::Int),
                Node::ScalarDnumber(_) => ProjectConstant::Literal(Kind::Float),
                _ => continue,
            };
            self.constants.insert(key, constant);
        }
    }

    /// Folds in a collector of files that come after the ones collected here.
    pub fn merge(&mut self, other: ConstantCollector) {
        self.constants.extend(other.constants);
        for (key, count) in other.seen {
            *self.seen.entry(key).or_default() += count;
        }
    }

    /// What `class::NAME` holds, when one class of that name is declared.
    fn value(&self, key: &str) -> Option<ProjectConstant> {
        let (class_name, _) = key.split_once("::")?;
        if self.seen.get(class_name) != Some(&1) {
            return None;
        }
        self.constants.get(key).copied()
    }

    /// The native type of the literal `class::NAME` holds, the class fully qualified.
    pub fn literal_type(&self, class_name: &str, constant_name: &str) -> Option<String> {
        let ProjectConstant::Literal(kind) = self.value(&format!("{}::{constant_name}", class_key(class_name)))? else {
            return None;
        };
        match kind {
            Kind::String => Some("string".to_string()),
            Kind::Int => Some("int".to_string()),
            Kind::Float => Some("float".to_string()),
            _ => None,
        }
    }
}

/// Narrows assertEquals() to assertSame() for values of one scalar type.
#[derive(Default)]
pub struct AssertEqualsToSame {
    constants: Option<Arc<ConstantCollector>>,
    signatures: Option<Arc<Collector>>,
    class_registry: Option<Arc<Registry>>,
}

impl AssertEqualsToSame {
    pub fn new() -> Self {
        Self::default()
    }

    /// Also reads the class constants and enum cases other files declare.
    pub fn with_constants(constants: Arc<ConstantCollector>) -> Self {
        AssertEqualsToSame {
            constants: Some(constants),
            signatures: None,
            class_registry: None,
        }
    }

    /// Also types the method and static calls by the return type the collected classes declare.
    pub fn with_signatures(mut self, signatures: Arc<Collector>) -> Self {
        self.signatures = Some(signatures);
        self
    }

    /// Judges test cases by the project-wide class hierarchy.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for AssertEqualsToSame {
    fn name(&self) -> &'static str {
        "assert-equals-to-same"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let flow = context.types(root, self.signatures.as_deref());
        let renames = self.renames(root, &flow, context);
        if renames.is_empty() {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if renames.contains(&call_key(node)) {
                rename_call(context.arena, node, "assertSame");
                changed = true;
            }
            true
        });
        changed
    }
}

impl AssertEqualsToSame {
    /// The assertEquals() calls to rename, known by their address.
    fn renames(&self, root: &Node<'_>, flow: &TypeMap, context: &FileContext<'_>) -> HashSet<usize> {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let calls = test_classes.calls(root);
        let mut outside_test_case = HashSet::new();
        collect_calls_outside_test_case(root, false, &test_classes, &mut outside_test_case);
        let mut renames = HashSet::new();
        let mut types: Option<Checker<'_, '_, '_>> = None;
        scope::walk(root, &mut |node, scope| {
            if !calls.contains(node) || outside_test_case.contains(&call_key(node)) {
                return;
            }
            if !call_name(node).unwrap_or_default().eq_ignore_ascii_case("assertEquals") {
                return;
            }
            let Some(arguments) = call_positional_arguments(node) else {
                return;
            };
            // a fourth argument is the delta of PHPUnit's old assertEquals() signature
            if arguments.len() < 2 || arguments.len() > 3 {
                return;
            }
            let (Some(expected), Some(actual)) = (&arguments[0].expr, &arguments[1].expr) else {
                return;
            };
            let types = types.get_or_insert_with(|| Checker {
                resolver: Values::new(root, context),
                constants: class_constants(root),
                flow,
                project_constants: self.constants.as_deref(),
                calls: self.signatures.as_deref().map(|signatures| CallTypes {
                    root,
                    objects: context.object_types(root, Some(signatures)),
                    signatures,
                }),
            });
            if types.is_strict_safe(expected, actual, scope) {
                renames.insert(call_key(node));
            }
        });
        renames
    }
}

/// Records the calls whose innermost class, named or anonymous, extends no test case.
fn collect_calls_outside_test_case(
    node: &Node<'_>,
    outside: bool,
    test_classes: &TestClasses,
    calls: &mut HashSet<usize>,
) {
    if outside && matches!(node, Node::ExprMethodCall(_) | Node::ExprStaticCall(_)) {
        calls.insert(call_key(node));
    }
    for_each_child(node, &mut |child| {
        let child_outside = match child {
            Node::StmtClass(class) => !test_classes.is_test_case(class),
            Node::StmtTrait(_) | Node::StmtInterface(_) | Node::StmtEnum(_) => false,
            _ => outside,
        };
        collect_calls_outside_test_case(child, child_outside, test_classes, calls);
    });
}

fn call_key(node: &Node<'_>) -> usize {
    match node {
        Node::ExprMethodCall(call) => &**call as *const _ as usize,
        Node::ExprStaticCall(call) => &**call as *const _ as usize,
        _ => 0,
    }
}

/// A class constant's value: a node of this file, or what another file holds.
enum Constant<'t, 'a> {
    Local(&'t Node<'a>),
    Project(ProjectConstant),
}

impl Constant<'_, '_> {
    fn is_enum_case(&self) -> bool {
        matches!(
            self,
            Constant::Local(Node::StmtEnumCase(_)) | Constant::Project(ProjectConstant::EnumCase)
        )
    }
}

/// Types a call by the native return type of the method it reaches.
struct CallTypes<'t, 'a, 'r> {
    root: &'t Node<'a>,
    objects: Types<'r>,
    signatures: &'r Collector,
}

impl<'t, 'a> CallTypes<'t, 'a, '_> {
    /// The kind of a method or static call, or of a local whose only definition is one.
    fn kind(&self, expr: &Node<'a>, scope: &Scope<'t, 'a>) -> Kind {
        match expr {
            Node::ExprBrackets(brackets) => brackets
                .expr
                .as_ref()
                .map_or(Kind::Unknown, |inner| self.kind(inner, scope)),
            Node::ExprVariable(variable) => identifier_name(variable.name.as_ref())
                .and_then(|name| sole_definition(self.root, name, scope))
                .and_then(|(value, _)| value)
                .filter(|value| is_call(value))
                .map_or(Kind::Unknown, |value| self.kind(value, scope)),
            Node::ExprMethodCall(call) => self.returned_kind(
                call.var
                    .as_ref()
                    .and_then(|object| self.objects.object_types(object, scope)),
                call.method.as_ref(),
            ),
            Node::ExprStaticCall(call) => self.returned_kind(
                call.class
                    .as_ref()
                    .and_then(|class| self.objects.class_types(class, scope)),
                call.call.as_ref(),
            ),
            _ => Kind::Unknown,
        }
    }

    /// The kind the method returns on every one of the classes.
    fn returned_kind(&self, class_names: Option<Vec<String>>, method: Option<&Node<'_>>) -> Kind {
        let (Some(class_names), Some(method_name)) = (class_names, identifier_name(method)) else {
            return Kind::Unknown;
        };
        let mut kinds = class_names.iter().map(|class_name| {
            let method = self.signatures.declared_method(class_name, method_name);
            match method.map(|method| method.return_type.text.as_str()) {
                Some("string") => Kind::String,
                Some("int") => Kind::Int,
                Some("float") => Kind::Float,
                Some("bool") => Kind::Bool,
                _ => Kind::Unknown,
            }
        });
        let Some(first) = kinds.next() else {
            return Kind::Unknown;
        };
        if kinds.all(|kind| kind == first) {
            first
        } else {
            Kind::Unknown
        }
    }
}

/// The type of a non-empty string or a non-zero int literal.
fn truthy_literal(expr: &Node<'_>) -> Option<Atom> {
    match expr {
        Node::ScalarString(_) => string_value(expr)
            .filter(|value| !value.is_empty())
            .map(|_| Atom::String),
        Node::ScalarLnumber(number) => text(number.value)
            .bytes()
            .any(|byte| matches!(byte, b'1'..=b'9'))
            .then_some(Atom::Int),
        _ => None,
    }
}

fn is_call(expr: &Node<'_>) -> bool {
    matches!(expr, Node::ExprMethodCall(_) | Node::ExprStaticCall(_))
}

struct Checker<'t, 'a, 'r> {
    resolver: Values<'t, 'a>,
    flow: &'r TypeMap,
    constants: HashMap<String, &'t Node<'a>>,
    project_constants: Option<&'t ConstantCollector>,
    calls: Option<CallTypes<'t, 'a, 'r>>,
}

impl<'t, 'a> Checker<'t, 'a, '_> {
    /// Whether expected and actual are of one scalar type, so == and === agree
    /// on them.
    fn is_strict_safe(&self, expected: &'t Node<'a>, actual: &'t Node<'a>, scope: &Scope<'t, 'a>) -> bool {
        // an enum case equals only itself, so == and === agree whatever it meets
        if let Node::ExprClassConstFetch(fetch) = expected
            && self.constant_value(fetch).is_some_and(|value| value.is_enum_case())
        {
            return true;
        }
        if self.is_constant_bool_or_null(expected) || is_numeric_string(expected) {
            return false;
        }
        if self.is_nullable_of_truthy(expected, actual) {
            return true;
        }
        let expected_kind = self.kind(expected, scope);
        match expected_kind {
            Kind::Int | Kind::Float | Kind::String | Kind::Bool => self.kind(actual, scope) == expected_kind,
            Kind::Array => {
                let (Some(expected_array), Some(actual_array)) =
                    (self.literal_array(expected), self.literal_array(actual))
                else {
                    return false;
                };
                self.same_shape(expected_array, actual_array)
            }
            _ => false,
        }
    }

    /// Whether actual is null or of the type of the truthy literal expected, which null never loosely equals.
    fn is_nullable_of_truthy(&self, expected: &Node<'_>, actual: &Node<'_>) -> bool {
        let Some(atom) = truthy_literal(expected) else {
            return false;
        };
        self.flow
            .get_defined(actual)
            .is_some_and(|known| known.atoms().contains(&Atom::Null) && known.without_null().is(&atom))
    }

    fn kind(&self, expr: &'t Node<'a>, scope: &Scope<'t, 'a>) -> Kind {
        let Node::ExprClassConstFetch(fetch) = expr else {
            let kind = self.flow.kind(expr);
            return match &self.calls {
                Some(calls) if kind == Kind::Unknown => calls.kind(expr, scope),
                _ => kind,
            };
        };
        match self.constant_value(fetch) {
            Some(Constant::Local(value))
                if !matches!(value, Node::StmtEnumCase(_)) && !self.is_constant_bool_or_null(value) =>
            {
                self.flow.kind(value)
            }
            Some(Constant::Project(ProjectConstant::Literal(kind))) => kind,
            _ => Kind::Unknown,
        }
    }

    fn is_constant_bool_or_null(&self, expr: &'t Node<'a>) -> bool {
        let expr = self.resolver.get(expr).unwrap_or(expr);
        boolexpr::is_true(expr) || boolexpr::is_false(expr) || funccall::is_constant(expr, "null")
    }

    /// The array literal an expression is, or a local holds.
    fn literal_array(&self, expr: &'t Node<'a>) -> Option<&'t ExprArray<'a>> {
        match self.resolver.get(expr) {
            Some(Node::ExprArray(array)) => Some(array),
            Some(_) => None,
            None => match expr {
                Node::ExprArray(array) => Some(array),
                _ => None,
            },
        }
    }

    /// Whether two array literals have the same keys in the same order, and at
    /// each key values of one scalar type, or arrays of the same shape.
    fn same_shape(&self, expected: &'t ExprArray<'a>, actual: &'t ExprArray<'a>) -> bool {
        let Some((expected_keys, expected_values)) = array_entries(expected) else {
            return false;
        };
        let Some((actual_keys, actual_values)) = array_entries(actual) else {
            return false;
        };
        if expected_keys != actual_keys {
            return false;
        }
        for (expected_value, actual_value) in expected_values.into_iter().zip(actual_values) {
            match (expected_value, actual_value) {
                (Node::ExprArray(expected_nested), Node::ExprArray(actual_nested)) => {
                    if !self.same_shape(expected_nested, actual_nested) {
                        return false;
                    }
                }
                (Node::ExprArray(_), _) | (_, Node::ExprArray(_)) => return false,
                _ => {
                    let kind = self.flow.kind(expected_value);
                    if !matches!(kind, Kind::Int | Kind::Float | Kind::String) || self.flow.kind(actual_value) != kind {
                        return false;
                    }
                }
            }
        }
        true
    }

    /// The value of `Foo::NAME` when this file, or another the collector
    /// scanned, declares Foo with that constant.
    fn constant_value(&self, fetch: &ExprClassConstFetch<'_>) -> Option<Constant<'t, 'a>> {
        let class = fetch.class.as_ref()?;
        if !matches!(
            class,
            Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_)
        ) {
            return None;
        }
        let class_name = resolved_name(class)?;
        let constant_name = identifier_name(fetch.r#const.as_ref())?;
        let key = format!("{}::{constant_name}", class_key(class_name));
        if let Some(value) = self.constants.get(&key) {
            return Some(Constant::Local(value));
        }
        self.project_constants?.value(&key).map(Constant::Project)
    }
}

/// Whether a string literal is one PHP's is_numeric() may accept.
fn is_numeric_string(expr: &Node<'_>) -> bool {
    let Some(text) = funccall::plain_string(expr) else {
        return false;
    };
    let text = text.trim();
    text.parse::<f64>()
        .is_ok_and(|value| value.is_finite() || text.to_ascii_lowercase().contains(['i', 'n']))
}

/// The keys and values of an array literal whose keys are all implicit, int
/// literals or non-numeric string literals.
fn array_entries<'t, 'a>(array: &'t ExprArray<'a>) -> Option<(Vec<String>, Vec<&'t Node<'a>>)> {
    let mut keys = Vec::new();
    let mut values = Vec::new();
    let mut next_index: i64 = 0;
    for item in array.items.iter().flatten() {
        let Node::ExprArrayItem(item) = item else {
            return None;
        };
        if item.ellipsis_tkn.is_some() || item.ampersand_tkn.is_some() {
            return None;
        }
        let value = item.val.as_ref()?;
        match &item.key {
            None => {
                keys.push(format!("i:{next_index}"));
                next_index += 1;
            }
            Some(Node::ScalarLnumber(key)) => {
                let index = text(key.value).parse::<i64>().ok()?;
                keys.push(format!("i:{index}"));
                next_index = next_index.max(index.saturating_add(1));
            }
            Some(key) => {
                let text = funccall::plain_string(key)?;
                if is_numeric_string(key) {
                    return None;
                }
                keys.push(format!("s:{text}"));
            }
        }
        values.push(value);
    }
    Some((keys, values))
}

fn class_key(class_name: &str) -> String {
    class_name.strip_prefix('\\').unwrap_or(class_name).to_lowercase()
}

/// The attributes of a class, interface or enum declaration.
fn class_like_attributes<'t, 'a>(node: &'t Node<'a>) -> Option<&'t Attributes<'a>> {
    match node {
        Node::StmtClass(class) => Some(&class.attributes),
        Node::StmtInterface(interface) => Some(&interface.attributes),
        Node::StmtEnum(enumeration) => Some(&enumeration.attributes),
        _ => None,
    }
}

/// Maps `class::NAME`, the class lowercased, to the value of every constant a
/// named class, interface or enum of the file declares, and to the
/// declaration of every enum case.
fn class_constants<'t, 'a>(root: &'t Node<'a>) -> HashMap<String, &'t Node<'a>> {
    let mut constants = HashMap::new();
    inspect(root, &mut |node| {
        let (attributes, statements) = match node {
            Node::StmtClass(class) if class.name.is_some() => (&class.attributes, &class.stmts),
            Node::StmtInterface(interface) => (&interface.attributes, &interface.stmts),
            Node::StmtEnum(enumeration) => (&enumeration.attributes, &enumeration.stmts),
            _ => return true,
        };
        let Some(class_name) = attributes_resolved_name(attributes) else {
            return true;
        };
        let class_name = class_key(class_name);
        for statement in statements.iter().flatten() {
            match statement {
                Node::StmtEnumCase(enum_case) => {
                    if let Some(name) = identifier_name(enum_case.name.as_ref()) {
                        constants.insert(format!("{class_name}::{name}"), statement);
                    }
                }
                Node::StmtClassConstList(list) => {
                    for constant in list.consts.iter().flatten() {
                        if let Node::StmtConstant(constant) = constant
                            && let (Some(name), Some(value)) = (identifier_name(constant.name.as_ref()), &constant.expr)
                        {
                            constants.insert(format!("{class_name}::{name}"), value);
                        }
                    }
                }
                _ => {}
            }
        }
        true
    });
    constants
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{AssertEqualsToSame, ConstantCollector};
    use rustor_base::classsignature::Collector;
    use rustor_base::testing::{assert_rule, with_root};

    #[test]
    fn keeps_an_item_only_a_docblock_types() {
        let source = r"<?php

final class Names
{
    /** @return array<string> */
    public function all(): array
    {
        return [100];
    }
}

final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $names = (new Names())->all();
        self::assertIsArray($names);
        self::assertNotEmpty($names);
        self::assertEquals('first', $names[0]);
    }
}
";
        assert_rule(&AssertEqualsToSame::new(), source, source);
    }

    #[test]
    fn narrows_int_locals() {
        assert_rule(
            &AssertEqualsToSame::new(),
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $int = 1;\n        $expectedInt = 1;\n        $this->assertEquals($expectedInt, $int);\n    }\n}\n",
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $int = 1;\n        $expectedInt = 1;\n        $this->assertSame($expectedInt, $int);\n    }\n}\n",
        );
    }

    #[test]
    fn skips_assertnotequals() {
        let source = "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        self::assertNotEquals('foo', 'bar');\n        self::assertNotEquals('', $this->signature());\n    }\n    private function signature(): string {\n        return 'some';\n    }\n}\n";
        assert_rule(&AssertEqualsToSame::new(), source, source);
    }

    #[test]
    fn narrows_arrays_with_the_same_key_order() {
        assert_rule(
            &AssertEqualsToSame::new(),
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $expected = ['pack_keys' => 'DEFAULT', 'row_format' => 'REDUNDANT'];\n        $actual = ['pack_keys' => 'DEFAULT', 'row_format' => 'REDUNDANT'];\n        $this->assertEquals($expected, $actual);\n    }\n}\n",
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $expected = ['pack_keys' => 'DEFAULT', 'row_format' => 'REDUNDANT'];\n        $actual = ['pack_keys' => 'DEFAULT', 'row_format' => 'REDUNDANT'];\n        $this->assertSame($expected, $actual);\n    }\n}\n",
        );
    }

    #[test]
    fn narrows_bool_parameters() {
        assert_rule(
            &AssertEqualsToSame::new(),
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test(bool $expected, bool $actual) {\n        $this->assertEquals($expected, $actual);\n    }\n}\n",
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test(bool $expected, bool $actual) {\n        $this->assertSame($expected, $actual);\n    }\n}\n",
        );
    }

    #[test]
    fn skips_arrays_in_another_key_order() {
        let source = "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $expected = ['a' => 1, 'b' => 2];\n        $actual = ['b' => 2, 'a' => 1];\n        $this->assertEquals($expected, $actual);\n    }\n}\n";
        assert_rule(&AssertEqualsToSame::new(), source, source);
    }

    #[test]
    fn skips_an_int_against_a_float() {
        let source = "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertEquals(1, 1.0);\n    }\n}\n";
        assert_rule(&AssertEqualsToSame::new(), source, source);
    }

    #[test]
    fn skips_a_numeric_string() {
        let source = "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test(string $value) {\n        $this->assertEquals('1', $value);\n    }\n}\n";
        assert_rule(&AssertEqualsToSame::new(), source, source);
    }

    #[test]
    fn skips_a_bool_literal() {
        let source = "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test(bool $value) {\n        $this->assertEquals(true, $value);\n    }\n}\n";
        assert_rule(&AssertEqualsToSame::new(), source, source);
    }

    #[test]
    fn narrows_an_enum_case_expected_value() {
        assert_rule(
            &AssertEqualsToSame::new(),
            "<?php\nenum Side { case LEFT; }\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test($result) {\n        $this->assertEquals(Side::LEFT, $result);\n    }\n}\n",
            "<?php\nenum Side { case LEFT; }\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test($result) {\n        $this->assertSame(Side::LEFT, $result);\n    }\n}\n",
        );
    }

    #[test]
    fn skips_an_unknown_actual_value() {
        let source = "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test($result) {\n        $this->assertEquals('test', $result);\n    }\n}\n";
        assert_rule(&AssertEqualsToSame::new(), source, source);
    }

    #[test]
    fn skips_a_nullable_actual_value_against_a_falsy_literal() {
        let source = "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test(?int $value) {\n        $this->assertEquals(0, $value);\n    }\n}\n";
        assert_rule(&AssertEqualsToSame::new(), source, source);
    }

    #[test]
    fn narrows_a_nullable_actual_value_against_a_truthy_literal() {
        let source = "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test(?int $value, ?string $name) {\n        $this->assertEquals(5, $value);\n        $this->assertEquals('some', $name);\n        $this->assertEquals('some', $value);\n    }\n}\n";
        let expected = "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test(?int $value, ?string $name) {\n        $this->assertSame(5, $value);\n        $this->assertSame('some', $name);\n        $this->assertEquals('some', $value);\n    }\n}\n";
        assert_rule(&AssertEqualsToSame::new(), source, expected);
    }

    #[test]
    fn skips_a_call_in_an_anonymous_class() {
        let source = "<?php\nuse PHPUnit\\Framework\\Assert;\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $helper = new class() extends Helper {\n            public function get(string $name): string {\n                Assert::assertEquals('param_a', $name);\n                return 'value';\n            }\n        };\n    }\n}\n";
        assert_rule(&AssertEqualsToSame::new(), source, source);
    }

    #[test]
    fn reads_constants_of_other_files() {
        let source = "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test(string $result) {\n        $this->assertEquals(\\App\\Position::TOP, $result);\n        $this->assertEquals(\\App\\Position::COUNT, $result);\n    }\n}\n";
        let expected = "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test(string $result) {\n        $this->assertSame(\\App\\Position::TOP, $result);\n        $this->assertEquals(\\App\\Position::COUNT, $result);\n    }\n}\n";
        let constants_source = "<?php\nnamespace App;\nfinal class Position {\n    public const TOP = 'top';\n    public const COUNT = 2;\n}\n";

        let mut constants = ConstantCollector::new();
        with_root(constants_source, |_, root| constants.collect(root));
        assert_rule(
            &AssertEqualsToSame::with_constants(Arc::new(constants)),
            source,
            expected,
        );
    }

    /// Runs the rule on the body of a test method, with the Book and Sheet classes collected.
    fn assert_call_rule(body: &str, expected_body: &str) {
        let classes = "<?php\nnamespace App;\nclass Book {\n    public static function load(): Book {}\n    public function getSheet(): Sheet {}\n}\nclass Sheet {\n    public function getTitle(): string {}\n    public function getIndex(): int {}\n    public function getName(): ?string {}\n    public function getValue(): mixed {}\n    public static function letter(int $index): string {}\n}\n";
        let test = |body: &str| {
            format!(
                "<?php\nuse App\\Book;\nuse App\\Sheet;\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {{\n    public function test() {{\n        {body}\n    }}\n}}\n"
            )
        };
        let mut signatures = Collector::new();
        with_root(classes, |_, root| signatures.collect(root));
        assert_rule(
            &AssertEqualsToSame::new().with_signatures(Arc::new(signatures)),
            &test(body),
            &test(expected_body),
        );
    }

    #[test]
    fn narrows_calls_by_their_declared_return_type() {
        assert_call_rule(
            "$book = new Book(); self::assertEquals('A', $book->getSheet()->getTitle());",
            "$book = new Book(); self::assertSame('A', $book->getSheet()->getTitle());",
        );
        assert_call_rule(
            "self::assertEquals('A', Sheet::letter(1));",
            "self::assertSame('A', Sheet::letter(1));",
        );
        assert_call_rule(
            "$book = Book::load(); self::assertEquals(1, $book->getSheet()->getIndex());",
            "$book = Book::load(); self::assertSame(1, $book->getSheet()->getIndex());",
        );
    }

    #[test]
    fn narrows_a_local_holding_a_call() {
        assert_call_rule(
            "$title = Sheet::letter(1); self::assertEquals('A', $title);",
            "$title = Sheet::letter(1); self::assertSame('A', $title);",
        );
    }

    #[test]
    fn skips_calls_of_another_nullable_or_mixed_type() {
        for body in [
            "$sheet = new Sheet(); self::assertEquals('A', $sheet->getIndex());",
            "$sheet = new Sheet(); self::assertEquals('', $sheet->getName());",
            "$sheet = new Sheet(); self::assertEquals('A', $sheet->getValue());",
            "$sheet = new Sheet(); self::assertEquals('1', $sheet->getTitle());",
            "self::assertEquals('A', $sheet->getTitle());",
        ] {
            assert_call_rule(body, body);
        }
    }
}
