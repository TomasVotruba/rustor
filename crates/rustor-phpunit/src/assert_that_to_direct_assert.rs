//! Turns `$this->assertThat($value, $this->isTrue())` into the direct
//! `$this->assertTrue($value)`, and `assertThat($value, $this->equalTo($expected))`
//! into `assertEquals($expected, $value)`, inside PHPUnit test cases.

use std::sync::Arc;

use php_parser::ast::{Arena, Node, Vec};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::positional_arguments;
use rustor_base::rule::internal::classscope::{self, Kind};
use rustor_base::rule::internal::funccall::plain_string;
use rustor_base::rule::internal::phpunit::{TestClasses, rename_call, reprint_arguments};

/// Maps an argument-less constraint to its direct assert.
const CONSTRAINT_ASSERTS: [(&str, &str); 10] = [
    ("isTrue", "assertTrue"),
    ("isFalse", "assertFalse"),
    ("isNull", "assertNull"),
    ("isEmpty", "assertEmpty"),
    ("isCountable", "assertIsCountable"),
    ("isArray", "assertIsArray"),
    ("isString", "assertIsString"),
    ("isInt", "assertIsInt"),
    ("isFloat", "assertIsFloat"),
    ("isBool", "assertIsBool"),
];

/// Maps an isType() name to the assert PHPUnit declares for it.
const TYPE_ASSERTS: [(&str, &str); 11] = [
    ("array", "assertIsArray"),
    ("bool", "assertIsBool"),
    ("callable", "assertIsCallable"),
    ("float", "assertIsFloat"),
    ("int", "assertIsInt"),
    ("iterable", "assertIsIterable"),
    ("numeric", "assertIsNumeric"),
    ("object", "assertIsObject"),
    ("resource", "assertIsResource"),
    ("scalar", "assertIsScalar"),
    ("string", "assertIsString"),
];

/// Replaces assertThat() with a known constraint by the direct assert.
#[derive(Default)]
pub struct AssertThatToDirectAssert {
    class_registry: Option<Arc<Registry>>,
}

impl AssertThatToDirectAssert {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

enum Rewrite {
    /// `assertEquals($expected, $value)`.
    Equals,
    /// The named assert, the constraint argument dropped.
    Direct(&'static str),
}

impl Rule for AssertThatToDirectAssert {
    fn name(&self) -> &'static str {
        "assert-that-to-direct-assert"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let mut changed = false;
        classscope::walk_mut(root, &|class| test_classes.is_test_case(class), &mut |node, scope| {
            if !matches!(node, Node::ExprMethodCall(_)) {
                return true;
            }
            let in_test_case = scope.kind == Kind::Class && scope.class == Some(true);
            if test_classes.call_name(node, in_test_case) != Some("assertThat") {
                return true;
            }
            if let Some(rewrite) = rewrite_of(node, &test_classes, in_test_case) {
                refactor(arena, node, rewrite);
                changed = true;
            }
            true
        });
        changed
    }
}

fn rewrite_of(call: &Node<'_>, test_classes: &TestClasses, in_test_case: bool) -> Option<Rewrite> {
    let Node::ExprMethodCall(call) = call else {
        return None;
    };
    let arguments = positional_arguments(call.args.as_deref().unwrap_or_default())?;
    if arguments.len() < 2 {
        return None;
    }
    let constraint @ Node::ExprMethodCall(typed) = arguments[1].expr.as_ref()? else {
        return None;
    };
    let constraint_name = test_classes.call_name(constraint, in_test_case)?;
    let constraint_arguments = positional_arguments(typed.args.as_deref().unwrap_or_default())?;

    if constraint_name == "equalTo" {
        return (constraint_arguments.len() == 1).then_some(Rewrite::Equals);
    }
    let mut assert_name = lookup(&CONSTRAINT_ASSERTS, constraint_name);
    if assert_name.is_some() && !constraint_arguments.is_empty() {
        return None;
    }
    if constraint_name == "isType" {
        let [type_argument] = constraint_arguments.as_slice() else {
            return None;
        };
        let type_name = plain_string(type_argument.expr.as_ref()?)?;
        assert_name = lookup(&TYPE_ASSERTS, type_name);
    }
    assert_name.map(Rewrite::Direct)
}

fn refactor<'a>(arena: &'a Arena, node: &mut Node<'a>, rewrite: Rewrite) {
    let name = match rewrite {
        Rewrite::Equals => "assertEquals",
        Rewrite::Direct(name) => name,
    };
    rename_call(arena, node, name);
    let Node::ExprMethodCall(call) = node else {
        return;
    };
    let Some(old) = call.args.take() else {
        return;
    };
    let mut old = old.into_iter();
    let (Some(value), Some(constraint)) = (old.next(), old.next()) else {
        return;
    };
    let mut arguments = Vec::new_in(arena);
    if let Rewrite::Equals = rewrite {
        let Some(expected) = constraint_argument(constraint) else {
            return;
        };
        arguments.push(expected);
    }
    arguments.push(value);
    arguments.extend(old);
    call.separator_tkns = Some(reprint_arguments(
        arena,
        &mut arguments,
        &mut call.close_parenthesis_tkn,
    ));
    call.args = Some(arguments);
}

/// The single argument of the `equalTo()` call an argument holds.
fn constraint_argument<'a>(mut argument: Node<'a>) -> Option<Node<'a>> {
    let Node::Argument(argument) = &mut argument else {
        return None;
    };
    let Some(Node::ExprMethodCall(constraint)) = argument.expr.take() else {
        return None;
    };
    constraint.args.take()?.into_iter().next()
}

fn lookup(table: &[(&str, &'static str)], key: &str) -> Option<&'static str> {
    table
        .iter()
        .find(|(candidate, _)| *candidate == key)
        .map(|(_, value)| *value)
}

#[cfg(test)]
mod tests {
    use super::AssertThatToDirectAssert;
    use rustor_base::testing::assert_rule;

    fn wrap(body: &str) -> String {
        format!(
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase\n{{\n    public function test()\n    {{\n        {body}\n    }}\n}}\n"
        )
    }

    #[test]
    fn rewrites_known_constraints() {
        let cases = [
            (
                "$this->assertThat('value', $this->equalTo('expectedValue'));",
                "$this->assertEquals('expectedValue', 'value');",
            ),
            (
                "$this->assertThat('value', $this->isTrue());",
                "$this->assertTrue('value');",
            ),
            (
                "$this->assertThat('name', $this->isType('string'));",
                "$this->assertIsString('name');",
            ),
            (
                "$this->assertThat($value, $this->isNull(), 'message');",
                "$this->assertNull($value, 'message');",
            ),
            (
                "$this->assertThat($value, $this->isType('mixed'));",
                "$this->assertThat($value, $this->isType('mixed'));",
            ),
            (
                "$this->assertThat($value, $this->logicalNot($this->isTrue()));",
                "$this->assertThat($value, $this->logicalNot($this->isTrue()));",
            ),
            (
                "$this->assertThat(value: $value, constraint: $this->isTrue());",
                "$this->assertThat(value: $value, constraint: $this->isTrue());",
            ),
        ];
        for (body, expected) in cases {
            assert_rule(&AssertThatToDirectAssert::default(), &wrap(body), &wrap(expected));
        }
    }

    #[test]
    fn skips_non_test_class() {
        let source = "<?php\nfinal class Some\n{\n    public function run()\n    {\n        $this->assertThat('value', $this->isTrue());\n    }\n}\n";
        assert_rule(&AssertThatToDirectAssert::default(), source, source);
    }
}
