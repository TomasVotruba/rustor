//! Turns `assertTrue(is_dir($path))` and its negated forms into the specific
//! PHPUnit assert, such as `assertDirectoryExists($path)`, moving the
//! function's arguments up. A `!` before the function flips the assert.
//!
//! `in_array()` and `array_search()` compare loosely unless `$strict` is
//! `true`, so they become assertContainsEquals() instead of assertContains().
//!
//! `is_a()` with `$allow_string` set becomes assertInstanceOf() only when the
//! tested value is provably an object - a parameter typed with a class or
//! `object` that nothing else touches - since is_a() also accepts a class name
//! string that assertInstanceOf() rejects.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Arena, Argument, ExprVariable, IntoNode, Node};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg;
use rustor_base::rule::internal::classscope::{self, Kind};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::inspect;
use rustor_base::rule::internal::phpunit::{TestClasses, call_of, call_positional_arguments, rename_call};
use rustor_base::rule::internal::variablescope::{count_variable, has_hidden_access};

/// A function with its positive and negative assert, and the argument counts
/// it may take.
const SPECIFIC_ASSERTS: [(&str, &str, &str, usize, usize); 23] = [
    ("is_readable", "assertIsReadable", "assertNotIsReadable", 1, 1),
    ("array_key_exists", "assertArrayHasKey", "assertArrayNotHasKey", 2, 2),
    ("array_search", "assertContains", "assertNotContains", 2, 3),
    ("in_array", "assertContains", "assertNotContains", 2, 3),
    ("empty", "assertEmpty", "assertNotEmpty", 1, 1),
    ("file_exists", "assertFileExists", "assertFileDoesNotExist", 1, 1),
    ("is_dir", "assertDirectoryExists", "assertDirectoryDoesNotExist", 1, 1),
    ("is_infinite", "assertInfinite", "assertFinite", 1, 1),
    ("is_null", "assertNull", "assertNotNull", 1, 1),
    ("is_writable", "assertIsWritable", "assertNotIsWritable", 1, 1),
    ("is_nan", "assertNan", "", 1, 1),
    ("is_a", "assertInstanceOf", "assertNotInstanceOf", 2, 3),
    (
        "str_contains",
        "assertStringContainsString",
        "assertStringNotContainsString",
        2,
        2,
    ),
    ("is_array", "assertIsArray", "assertIsNotArray", 1, 1),
    ("is_bool", "assertIsBool", "assertIsNotBool", 1, 1),
    ("is_callable", "assertIsCallable", "assertIsNotCallable", 1, 1),
    ("is_float", "assertIsFloat", "assertIsNotFloat", 1, 1),
    ("is_int", "assertIsInt", "assertIsNotInt", 1, 1),
    ("is_iterable", "assertIsIterable", "assertIsNotIterable", 1, 1),
    ("is_numeric", "assertIsNumeric", "assertIsNotNumeric", 1, 1),
    ("is_object", "assertIsObject", "assertIsNotObject", 1, 1),
    ("is_scalar", "assertIsScalar", "assertIsNotScalar", 1, 1),
    ("is_string", "assertIsString", "assertIsNotString", 1, 1),
];

/// The asserts passing when the function returns true.
const POSITIVE_ASSERTS: [&str; 2] = ["assertTrue", "assertNotFalse"];
/// The asserts passing when the function returns false.
const NEGATIVE_ASSERTS: [&str; 2] = ["assertFalse", "assertNotTrue"];

/// The type names that are not a class.
const SCALAR_TYPE_NAMES: [&str; 13] = [
    "bool", "true", "false", "int", "float", "string", "array", "iterable", "callable", "mixed", "null", "void",
    "never",
];

/// Replaces assertTrue/False() over a check function with the specific assert.
#[derive(Default)]
pub struct AssertTrueFalseToSpecificMethod {
    class_registry: Option<Arc<Registry>>,
}

impl AssertTrueFalseToSpecificMethod {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for AssertTrueFalseToSpecificMethod {
    fn name(&self) -> &'static str {
        "assert-true-false-to-specific-method"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["assert"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let object_variables = collect_object_variables(root);
        let mut changed = false;
        classscope::walk_mut(root, &|class| test_classes.is_test_case(class), &mut |node, scope| {
            let in_test_case = scope.kind == Kind::Class && scope.class == Some(true);
            let Some(name) = test_classes.call_name(node, in_test_case) else {
                return true;
            };
            let positive = POSITIVE_ASSERTS.contains(&name);
            if !positive && !NEGATIVE_ASSERTS.contains(&name) {
                return true;
            }
            changed |= refactor(context.arena, node, positive, &object_variables);
            true
        });
        changed
    }
}

fn refactor<'a>(arena: &'a Arena, call: &mut Node<'a>, positive: bool, object_variables: &HashSet<usize>) -> bool {
    let Some((assert_name, order)) = plan(call, positive, object_variables) else {
        return false;
    };
    let Some(mut parts) = call_of(call) else {
        return false;
    };
    let Some(old_arguments) = parts.args.take() else {
        return false;
    };
    let mut old_arguments = old_arguments.into_iter();
    let Some(Node::Argument(checked)) = old_arguments.next() else {
        return true;
    };
    let function_arguments: Vec<Node<'a>> = match checked.expr.take().map(without_negation) {
        Some(Node::ExprEmpty(empty)) => empty
            .expr
            .take()
            .map(|expr| {
                Argument {
                    expr: Some(expr),
                    ..Default::default()
                }
                .node(arena)
            })
            .into_iter()
            .collect(),
        Some(Node::ExprFunctionCall(function)) => function.args.take().into_iter().flatten().collect(),
        _ => Vec::new(),
    };
    let mut slots: Vec<Option<Node<'a>>> = function_arguments.into_iter().map(Some).collect();
    let mut arguments: Vec<Node<'a>> = order
        .iter()
        .filter_map(|index| slots.get_mut(*index).and_then(Option::take))
        .collect();
    arguments.extend(old_arguments);
    parts.set_arguments_on_one_line(arena, arguments);
    rename_call(arena, call, assert_name);
    true
}

/// The specific assert and the order the function arguments move up in.
fn plan(call: &Node<'_>, positive: bool, object_variables: &HashSet<usize>) -> Option<(&'static str, Vec<usize>)> {
    let arguments = call_positional_arguments(call)?;
    let mut checked = arguments.first()?.expr.as_ref()?;
    let mut positive = positive;
    if let Node::ExprBooleanNot(negation) = checked {
        checked = negation.expr.as_ref()?;
        while let Node::ExprBrackets(brackets) = checked {
            checked = brackets.expr.as_ref()?;
        }
        positive = !positive;
    }
    let (function_name, function_arguments) = match checked {
        Node::ExprEmpty(empty) => ("empty".to_string(), vec![empty.expr.as_ref()]),
        Node::ExprFunctionCall(function) => {
            let part = funccall::single_name_part(function.function.as_ref())?;
            let function_arguments = callarg::positional_arguments(function.args.as_deref().unwrap_or_default())?;
            (
                text(part.value).to_lowercase(),
                function_arguments
                    .iter()
                    .map(|argument| argument.expr.as_ref())
                    .collect(),
            )
        }
        _ => return None,
    };
    let &(_, positive_name, negative_name, minimum, maximum) =
        SPECIFIC_ASSERTS.iter().find(|(name, ..)| *name == function_name)?;
    if function_arguments.len() < minimum || function_arguments.len() > maximum {
        return None;
    }
    let mut assert_name = if positive { positive_name } else { negative_name };
    if matches!(function_name.as_str(), "in_array" | "array_search") {
        // without $strict = true the search is loose, as assertContainsEquals()
        let strict = match function_arguments.get(2) {
            None => false,
            Some(Some(expr)) if funccall::is_constant(expr, "true") => true,
            Some(Some(expr)) if funccall::is_constant(expr, "false") => false,
            Some(_) => return None,
        };
        if !strict {
            assert_name = if positive {
                "assertContainsEquals"
            } else {
                "assertNotContainsEquals"
            };
        }
    }
    if assert_name.is_empty() {
        return None;
    }
    let order = match function_name.as_str() {
        "in_array" | "array_search" => vec![0, 1],
        "is_a" => {
            // is_a() with $allow_string also accepts a class name string
            if function_arguments.len() == 3
                && !function_arguments[2].is_some_and(|expr| funccall::is_constant(expr, "false"))
                && !is_object_variable(function_arguments[0], object_variables)
            {
                return None;
            }
            vec![1, 0]
        }
        "str_contains" => vec![1, 0],
        _ => (0..function_arguments.len()).collect(),
    };
    Some((assert_name, order))
}

/// Moves the checked expression out of a `!`, through any brackets around it.
fn without_negation(node: Node<'_>) -> Node<'_> {
    let Node::ExprBooleanNot(negation) = node else {
        return node;
    };
    let Some(mut inner) = negation.expr.take() else {
        return Node::ExprBooleanNot(negation);
    };
    while let Node::ExprBrackets(brackets) = inner {
        match brackets.expr.take() {
            Some(expr) => inner = expr,
            None => return Node::ExprBrackets(brackets),
        }
    }
    inner
}

fn is_object_variable(expr: Option<&Node<'_>>, object_variables: &HashSet<usize>) -> bool {
    matches!(expr, Some(Node::ExprVariable(variable))
        if object_variables.contains(&(&**variable as *const ExprVariable<'_> as usize)))
}

/// The addresses of the sole reads of parameters typed with a class or
/// `object`, in function bodies that mention the parameter nowhere else.
fn collect_object_variables(root: &Node<'_>) -> HashSet<usize> {
    let mut object_variables = HashSet::new();
    inspect(root, &mut |node| {
        let (params, body): (_, &[Node<'_>]) = match node {
            Node::StmtClassMethod(method) => match &method.stmt {
                Some(body) => (&method.params, std::slice::from_ref(body)),
                None => return true,
            },
            Node::StmtFunction(function) => (&function.params, function.stmts.as_deref().unwrap_or_default()),
            Node::ExprClosure(closure) => (&closure.params, closure.stmts.as_deref().unwrap_or_default()),
            _ => return true,
        };
        if body.iter().any(has_hidden_access) {
            return true;
        }
        for param in params.iter().flatten() {
            let Node::Parameter(param) = param else {
                continue;
            };
            if param.ampersand_tkn.is_some()
                || param.variadic_tkn.is_some()
                || param.default_value.is_some()
                || !is_object_type(param.r#type.as_ref())
            {
                continue;
            }
            let Some(Node::ExprVariable(variable)) = &param.var else {
                continue;
            };
            let Some(name) = identifier_name(variable.name.as_ref()) else {
                continue;
            };
            if body
                .iter()
                .map(|statement| count_variable(statement, name))
                .sum::<usize>()
                != 1
            {
                continue;
            }
            for statement in body {
                inspect(statement, &mut |child| {
                    if let Node::ExprVariable(variable) = child
                        && identifier_name(variable.name.as_ref()) == Some(name)
                    {
                        object_variables.insert(&**variable as *const ExprVariable<'_> as usize);
                    }
                    true
                });
            }
        }
        true
    });
    object_variables
}

/// Whether a declared type admits only objects: `object` or a class name.
fn is_object_type(type_node: Option<&Node<'_>>) -> bool {
    match type_node {
        Some(Node::Identifier(identifier)) => text(identifier.value).eq_ignore_ascii_case("object"),
        Some(Node::NameFullyQualified(_) | Node::NameRelative(_)) => true,
        Some(Node::Name(name)) => match name.parts.as_deref().unwrap_or_default() {
            [Node::NamePart(part)] => !SCALAR_TYPE_NAMES.contains(&text(part.value).to_lowercase().as_str()),
            [_] => false,
            _ => true,
        },
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::AssertTrueFalseToSpecificMethod;
    use rustor_base::testing::assert_rule;

    fn test_case(body: &str) -> String {
        format!(
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase\n{{\n    public function test()\n    {{\n        {body}\n    }}\n}}\n"
        )
    }

    #[test]
    fn rewrites() {
        let cases = [
            (
                r"$this->assertTrue(is_dir($directory));",
                r"$this->assertDirectoryExists($directory);",
            ),
            (
                r"$this->assertFalse(file_exists($file));",
                r"$this->assertFileDoesNotExist($file);",
            ),
            (
                r"$this->assertTrue(in_array('...', ['...'], true), 'argument');",
                r"$this->assertContains('...', ['...'], 'argument');",
            ),
            (
                r"$this->assertTrue(in_array($id, $ids));",
                r"$this->assertContainsEquals($id, $ids);",
            ),
            (
                r"$this->assertFalse(in_array($id, $ids));",
                r"$this->assertNotContainsEquals($id, $ids);",
            ),
            (
                r"$this->assertFalse(in_array($id, $ids, true));",
                r"$this->assertNotContains($id, $ids);",
            ),
            (
                r"$this->assertTrue(in_array($id, $ids, false));",
                r"$this->assertContainsEquals($id, $ids);",
            ),
            (
                r"self::assertNotFalse(str_contains('haystack', 'needle'));",
                r"self::assertStringContainsString('needle', 'haystack');",
            ),
            (r"$this->assertTrue(empty($items));", r"$this->assertEmpty($items);"),
            (
                r"$this->assertTrue(! empty($result));",
                r"$this->assertNotEmpty($result);",
            ),
            (r"$this->assertFalse(!empty($result));", r"$this->assertEmpty($result);"),
            (
                r"$this->assertTrue(! (is_dir($directory)), 'message');",
                r"$this->assertDirectoryDoesNotExist($directory, 'message');",
            ),
            (
                r"$this->assertTrue(!in_array($id, $ids, true));",
                r"$this->assertNotContains($id, $ids);",
            ),
            (r"self::assertFalse(! is_nan($value));", r"self::assertNan($value);"),
            (
                "$this->assertTrue(\n            is_a($value, 'SomeClass')\n        );",
                r"$this->assertInstanceOf('SomeClass', $value);",
            ),
        ];
        for (body, expected) in cases {
            assert_rule(
                &AssertTrueFalseToSpecificMethod::default(),
                &test_case(body),
                &test_case(expected),
            );
        }
    }

    #[test]
    fn keeps() {
        let bodies = [
            r"$this->assertTrue(is_a($value, Foo::class, true));",
            r"$this->assertFalse(is_nan($value));",
            r"$this->assertTrue(! is_nan($value));",
            r"$this->assertTrue(! $object->isDir());",
            r"$this->assertTrue(in_array($id, $ids, $strict));",
            r"$this->assertTrue(is_callable($value, true));",
            r"$this->assertTrue(is_string(value: $value)); $this->assertTrue(is_string(...$values));",
            r"self::assertFalse($object->isDir());",
        ];
        for body in bodies {
            let source = test_case(body);
            assert_rule(&AssertTrueFalseToSpecificMethod::default(), &source, &source);
        }
    }

    #[test]
    fn skips_non_test_class() {
        let source = "<?php\nfinal class Some\n{\n    public function run()\n    {\n        $this->assertTrue(is_dir($directory));\n    }\n}\n";
        assert_rule(&AssertTrueFalseToSpecificMethod::default(), source, source);
    }

    #[test]
    fn is_a_on_object_parameter() {
        assert_rule(
            &AssertTrueFalseToSpecificMethod::default(),
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test(object $exception)\n    {\n        self::assertTrue(is_a($exception, Foo::class, true));\n    }\n}\n",
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test(object $exception)\n    {\n        self::assertInstanceOf(Foo::class, $exception);\n    }\n}\n",
        );
    }
}
