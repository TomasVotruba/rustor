//! Turns assertEquals() into the stricter assertSame() when both values are
//! proven of the same scalar type, so the loose comparison can never have
//! mattered; assertNotEquals() becomes assertNotSame(). Arrays qualify when
//! both are literals with the same keys in the same order and scalar values of
//! matching types. An enum case expected value qualifies whatever it meets; a
//! class constant, of this file or another, is typed by its literal value. A
//! bool or null literal, a numeric string, and a nullable or unknown value are
//! declined, as are calls in a class that is no test case, like an anonymous one.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Attributes, ExprArray, ExprClassConstFetch, Node};
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};
use php_parser::visitor::walk::for_each_child;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::boolexpr;
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nativetype::{Kind, Resolver};
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::phpunit::{
    by_value_assert_calls, call_name, call_positional_arguments, extends_test_case, rename_call, test_case_calls,
};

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
        let resolver = Resolver::default();
        for (key, value) in class_constants(root) {
            let constant = match value {
                Node::StmtEnumCase(_) => ProjectConstant::EnumCase,
                Node::ScalarString(_) | Node::ScalarLnumber(_) | Node::ScalarDnumber(_) => {
                    ProjectConstant::Literal(resolver.kind(value))
                }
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
}

impl AssertEqualsToSame {
    pub fn new() -> Self {
        Self::default()
    }

    /// Also reads the class constants and enum cases other files declare.
    pub fn with_constants(constants: Arc<ConstantCollector>) -> Self {
        AssertEqualsToSame {
            constants: Some(constants),
        }
    }
}

impl Rule for AssertEqualsToSame {
    fn name(&self) -> &'static str {
        "assert-equals-to-same"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let renames = self.renames(root);
        if renames.is_empty() {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Some(name) = renames.get(&call_key(node)) {
                rename_call(context.arena, node, name);
                changed = true;
            }
            true
        });
        changed
    }
}

impl AssertEqualsToSame {
    /// The new name of each assert call to rename, known by its address.
    fn renames(&self, root: &Node<'_>) -> HashMap<usize, &'static str> {
        let calls = test_case_calls(root);
        let mut outside_test_case = HashSet::new();
        collect_calls_outside_test_case(root, false, &mut outside_test_case);
        let mut renames = HashMap::new();
        let mut types: Option<Checker<'_, '_>> = None;
        inspect(root, &mut |node| {
            if !calls.contains(node) || outside_test_case.contains(&call_key(node)) {
                return true;
            }
            let new_name = match call_name(node).unwrap_or_default().to_ascii_lowercase().as_str() {
                "assertequals" => "assertSame",
                "assertnotequals" => "assertNotSame",
                _ => return true,
            };
            let Some(arguments) = call_positional_arguments(node) else {
                return true;
            };
            // a fourth argument is the delta of PHPUnit's old assertEquals() signature
            if arguments.len() < 2 || arguments.len() > 3 {
                return true;
            }
            let (Some(expected), Some(actual)) = (&arguments[0].expr, &arguments[1].expr) else {
                return true;
            };
            let types = types.get_or_insert_with(|| {
                let by_value_calls = by_value_assert_calls(root);
                Checker {
                    resolver: Resolver::with_by_value_calls(root, &|call| by_value_calls.contains(call)),
                    constants: class_constants(root),
                    project_constants: self.constants.as_deref(),
                }
            });
            if types.is_strict_safe(expected, actual) {
                renames.insert(call_key(node), new_name);
            }
            true
        });
        renames
    }
}

/// Records the calls whose innermost class, named or anonymous, extends no test case.
fn collect_calls_outside_test_case(node: &Node<'_>, outside: bool, calls: &mut HashSet<usize>) {
    if outside && matches!(node, Node::ExprMethodCall(_) | Node::ExprStaticCall(_)) {
        calls.insert(call_key(node));
    }
    for_each_child(node, &mut |child| {
        let child_outside = match child {
            Node::StmtClass(class) => !extends_test_case(class),
            Node::StmtTrait(_) | Node::StmtInterface(_) | Node::StmtEnum(_) => false,
            _ => outside,
        };
        collect_calls_outside_test_case(child, child_outside, calls);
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

struct Checker<'t, 'a> {
    resolver: Resolver<'t, 'a>,
    constants: HashMap<String, &'t Node<'a>>,
    project_constants: Option<&'t ConstantCollector>,
}

impl<'t, 'a> Checker<'t, 'a> {
    /// Whether expected and actual are of one scalar type, so == and === agree
    /// on them.
    fn is_strict_safe(&self, expected: &'t Node<'a>, actual: &'t Node<'a>) -> bool {
        // an enum case equals only itself, so == and === agree whatever it meets
        if let Node::ExprClassConstFetch(fetch) = expected
            && self.constant_value(fetch).is_some_and(|value| value.is_enum_case())
        {
            return true;
        }
        if self.is_constant_bool_or_null(expected) || is_numeric_string(expected) {
            return false;
        }
        let expected_kind = self.kind(expected);
        match expected_kind {
            Kind::Int | Kind::Float | Kind::String | Kind::Bool => self.kind(actual) == expected_kind,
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

    fn kind(&self, expr: &'t Node<'a>) -> Kind {
        let Node::ExprClassConstFetch(fetch) = expr else {
            return self.resolver.kind(expr);
        };
        match self.constant_value(fetch) {
            Some(Constant::Local(value))
                if !matches!(value, Node::StmtEnumCase(_)) && !self.is_constant_bool_or_null(value) =>
            {
                self.resolver.kind(value)
            }
            Some(Constant::Project(ProjectConstant::Literal(kind))) => kind,
            _ => Kind::Unknown,
        }
    }

    fn is_constant_bool_or_null(&self, expr: &'t Node<'a>) -> bool {
        let expr = self.resolver.value(expr).unwrap_or(expr);
        boolexpr::is_true(expr) || boolexpr::is_false(expr) || funccall::is_constant(expr, "null")
    }

    /// The array literal an expression is, or a local holds.
    fn literal_array(&self, expr: &'t Node<'a>) -> Option<&'t ExprArray<'a>> {
        match self.resolver.value(expr) {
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
                    let kind = self.resolver.kind(expected_value);
                    if !matches!(kind, Kind::Int | Kind::Float | Kind::String)
                        || self.resolver.kind(actual_value) != kind
                    {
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
    use rustor_base::testing::{assert_rule, with_root};

    #[test]
    fn narrows_int_locals() {
        assert_rule(
            &AssertEqualsToSame::new(),
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $int = 1;\n        $expectedInt = 1;\n        $this->assertEquals($expectedInt, $int);\n    }\n}\n",
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $int = 1;\n        $expectedInt = 1;\n        $this->assertSame($expectedInt, $int);\n    }\n}\n",
        );
    }

    #[test]
    fn narrows_assertnotequals_of_literals() {
        assert_rule(
            &AssertEqualsToSame::new(),
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        self::assertNotEquals('foo', 'bar');\n    }\n}\n",
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        self::assertNotSame('foo', 'bar');\n    }\n}\n",
        );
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
    fn skips_a_nullable_actual_value() {
        let source = "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test(?int $value) {\n        $this->assertEquals(1, $value);\n    }\n}\n";
        assert_rule(&AssertEqualsToSame::new(), source, source);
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
}
