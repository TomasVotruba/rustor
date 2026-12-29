//! Turns assertNotEmpty() or assertNotNull() on a value that is an instance of
//! one class or null into assertInstanceOf(): `$this->assertNotNull($user)`
//! becomes `$this->assertInstanceOf(\App\User::class, $user)`. The class must be
//! proven from the code: a nullable typed parameter, property or method return,
//! a property documented so in its `@var`, or a local assigned only `new Foo`
//! or `null`. assertNotEmpty() on a `Countable` stays, as PHPUnit counts its
//! items. Where the next statement already asserts that class, the
//! assertion is dropped instead, or kept when it has a message or a comment.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::{leading_token, remove_statements, rewrite_statements, set_leading_trivia};
use rustor_base::rule::internal::phpunit::{
    AddedAsserts, TestClasses, call_name, call_positional_arguments, class_constant, variable_name,
};
use rustor_base::rule::internal::scope::walk;
use rustor_base::rule::internal::tokens::whitespace_only;

const ASSERT_NAMES: [&str; 2] = ["assertNotEmpty", "assertNotNull"];

/// Replaces a not-empty or not-null assertion on a nullable object with assertInstanceOf().
#[derive(Default)]
pub struct AssertEmptyNullableObjectToAssertInstanceof {
    class_registry: Option<Arc<Registry>>,
}

impl AssertEmptyNullableObjectToAssertInstanceof {
    /// Judges test cases by the project-wide class hierarchy.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for AssertEmptyNullableObjectToAssertInstanceof {
    fn name(&self) -> &'static str {
        "assert-empty-nullable-object-to-assert-instanceof"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let mut classes = nullable_classes(root, context, &test_classes, self.class_registry.as_deref());
        if classes.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = drop_repeated(root, context, &mut classes);
        test_classes.inspect_assert_calls(arena, root, &mut |call| {
            let Some(class_name) = call_key(call.node).and_then(|key| classes.get(&key)) else {
                return;
            };
            if call.set_arguments_with(|mut expressions| {
                expressions.insert(0, class_constant(arena, class_name));
                expressions
            }) {
                changed = true;
                call.rename("assertInstanceOf");
            }
        });
        changed
    }
}

/// The proven class of every candidate assertion's first argument, keyed by the call's address.
fn nullable_classes(
    root: &Node<'_>,
    context: &FileContext<'_>,
    test_classes: &TestClasses,
    class_registry: Option<&Registry>,
) -> HashMap<usize, String> {
    let calls = test_classes.calls(root);
    let mut classes = HashMap::new();
    if calls.is_empty() {
        return classes;
    }
    let resolver = context.object_types(root, class_registry);
    walk(root, &mut |node, scope| {
        if !calls.contains(node)
            || !call_name(node).is_some_and(|name| ASSERT_NAMES.iter().any(|each| name.eq_ignore_ascii_case(each)))
        {
            return;
        }
        let Some(argument) = call_positional_arguments(node)
            .and_then(|arguments| arguments.first().copied())
            .and_then(|argument| argument.expr.as_ref())
        else {
            return;
        };
        if let (Some(key), Some((class_name, true))) = (
            call_key(node),
            resolver.documented_nullable_object_type(argument, scope),
        ) {
            let counts_items = call_name(node).is_some_and(|name| name.eq_ignore_ascii_case("assertNotEmpty"))
                && resolver.is_subtype(class_name.trim_start_matches('\\'), "Countable");
            if !counts_items {
                classes.insert(key, class_name);
            }
        }
    });
    classes
}

/// Drops the candidates the next statement repeats as `assertInstanceOf()`, and
/// takes them out of classes, so one kept for its message or comment stays as is.
fn drop_repeated<'a>(root: &mut Node<'a>, context: &FileContext<'a>, classes: &mut HashMap<usize, String>) -> bool {
    let mut changed = false;
    rewrite_statements(root, &mut |statements| {
        let mut dropped = HashSet::new();
        for index in 1..statements.len() {
            let [statement, next] = &mut statements[index - 1..=index] else {
                continue;
            };
            let Some(key) = repeated_key(statement, next, classes) else {
                continue;
            };
            classes.remove(&key);
            if !has_message(statement) && !has_leading_comment(statement) && !has_leading_comment(next) {
                dropped.insert(key);
                // keeps the blank line above the dropped assert
                let whitespace = leading_token(statement).and_then(|leading| leading.free_floating);
                set_leading_trivia(context.arena, next, whitespace);
            }
        }
        if dropped.is_empty() {
            return;
        }
        changed = true;
        remove_statements(context.arena, statements, &mut |statement| {
            statement_call(statement).is_some_and(|(key, _)| dropped.contains(&key))
        });
    });
    changed
}

/// The key of a candidate statement whose class the next statement asserts on the same variable.
fn repeated_key(statement: &Node<'_>, next: &Node<'_>, classes: &HashMap<usize, String>) -> Option<usize> {
    let (key, call) = statement_call(statement)?;
    let class_name = classes.get(&key)?;
    let argument = call_positional_arguments(call)?.first()?.expr.as_ref()?;
    let mut asserts = AddedAsserts::default();
    asserts.add(variable_name(argument)?, class_name.trim_start_matches('\\'));
    asserts.is_redundant(next).then_some(key)
}

fn has_message(statement: &Node<'_>) -> bool {
    statement_call(statement)
        .and_then(|(_, call)| call_positional_arguments(call))
        .is_none_or(|arguments| arguments.len() > 1)
}

fn has_leading_comment(statement: &Node<'_>) -> bool {
    leading_token(statement).is_none_or(|leading| !whitespace_only(leading.free_floating))
}

fn statement_call<'t, 'a>(statement: &'t Node<'a>) -> Option<(usize, &'t Node<'a>)> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let call = expression.expr.as_ref()?;
    Some((call_key(call)?, call))
}

fn call_key(node: &Node<'_>) -> Option<usize> {
    match node {
        Node::ExprMethodCall(call) => Some(&**call as *const _ as usize),
        Node::ExprStaticCall(call) => Some(&**call as *const _ as usize),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::AssertEmptyNullableObjectToAssertInstanceof;
    use rustor_base::testing::{assert_rule, collector, registry};
    use std::sync::Arc;

    #[test]
    fn turns_assertnotnull_on_a_nullable_local_into_assertinstanceof() {
        assert_rule(
            &AssertEmptyNullableObjectToAssertInstanceof::default(),
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $someObject = mt_rand(0, 1) ? new SomeTypeObject() : null;\n        $this->assertNotNull($someObject);\n    }\n}\n",
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $someObject = mt_rand(0, 1) ? new SomeTypeObject() : null;\n        $this->assertInstanceOf(\\SomeTypeObject::class, $someObject);\n    }\n}\n",
        );
    }

    #[test]
    fn turns_assertnotempty_on_a_nullable_parameter_keeping_the_message() {
        assert_rule(
            &AssertEmptyNullableObjectToAssertInstanceof::default(),
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test(?User $user) {\n        $this->assertNotEmpty($user, 'message');\n    }\n}\n",
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test(?User $user) {\n        $this->assertInstanceOf(\\User::class, $user, 'message');\n    }\n}\n",
        );
    }

    #[test]
    fn skips_assertnull() {
        assert_rule(
            &AssertEmptyNullableObjectToAssertInstanceof::default(),
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $someObject = mt_rand(0, 1) ? new SomeTypeObject() : null;\n        $this->assertNull($someObject);\n    }\n}\n",
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $someObject = mt_rand(0, 1) ? new SomeTypeObject() : null;\n        $this->assertNull($someObject);\n    }\n}\n",
        );
    }

    #[test]
    fn skips_an_anonymous_class() {
        assert_rule(
            &AssertEmptyNullableObjectToAssertInstanceof::default(),
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $someObject = mt_rand(0, 1) ? new class {} : null;\n        $this->assertNotNull($someObject);\n    }\n}\n",
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $someObject = mt_rand(0, 1) ? new class {} : null;\n        $this->assertNotNull($someObject);\n    }\n}\n",
        );
    }

    #[test]
    fn skips_a_value_that_is_never_null() {
        assert_rule(
            &AssertEmptyNullableObjectToAssertInstanceof::default(),
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test(User $user) {\n        $this->assertNotNull($user);\n    }\n}\n",
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test(User $user) {\n        $this->assertNotNull($user);\n    }\n}\n",
        );
    }

    #[test]
    fn skips_two_classes() {
        assert_rule(
            &AssertEmptyNullableObjectToAssertInstanceof::default(),
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $someObject = mt_rand(0, 1) ? new First() : new Second();\n        $this->assertNotNull($someObject);\n    }\n}\n",
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $someObject = mt_rand(0, 1) ? new First() : new Second();\n        $this->assertNotNull($someObject);\n    }\n}\n",
        );
    }

    #[test]
    fn turns_assertnotnull_on_a_property_documented_as_nullable() {
        assert_rule(
            &AssertEmptyNullableObjectToAssertInstanceof::default(),
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    /** @var User|null */\n    private $user;\n    public function test() {\n        $this->assertNotNull($this->user);\n    }\n}\n",
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    /** @var User|null */\n    private $user;\n    public function test() {\n        $this->assertInstanceOf(\\User::class, $this->user);\n    }\n}\n",
        );
    }

    /// Wraps the statements in a test method after a nullable local.
    fn test_method(statements: &str) -> String {
        format!(
            r"<?php
namespace App;
final class SomeTest extends \PHPUnit\Framework\TestCase {{
    public function test() {{
        $error = null;
        try {{
            run();
        }} catch (SomeException $e) {{
            $error = $e;
        }}
{statements}
    }}
}}
"
        )
    }

    fn assert_statements(source: &str, expected: &str) {
        assert_rule(
            &AssertEmptyNullableObjectToAssertInstanceof::default(),
            &test_method(source),
            &test_method(expected),
        );
    }

    #[test]
    fn drops_an_assert_the_next_line_repeats() {
        assert_statements(
            r"        $this->assertNotNull($error);
        $this->assertInstanceOf(SomeException::class, $error);
        $this->assertSame('message', $error->getMessage());",
            r"        $this->assertInstanceOf(SomeException::class, $error);
        $this->assertSame('message', $error->getMessage());",
        );
    }

    #[test]
    fn keeps_the_blank_line_above_the_dropped_assert() {
        assert_statements(
            r"
        $this->assertNotNull($error);
        $this->assertInstanceOf(SomeException::class, $error);",
            r"
        $this->assertInstanceOf(SomeException::class, $error);",
        );
    }

    #[test]
    fn drops_the_first_statement_of_a_block() {
        assert_statements(
            r"        if (rand()) {
            $this->assertNotNull($error);
            self::assertInstanceOf(SomeException::class, $error);
        }",
            r"        if (rand()) {
            self::assertInstanceOf(SomeException::class, $error);
        }",
        );
    }

    #[test]
    fn keeps_a_repeated_assert_with_a_message_or_a_comment() {
        for assert in [
            "        $this->assertNotNull($error, 'No exception');",
            "        // the exception is required\n        $this->assertNotNull($error);",
            "        $this->assertNotNull($error); // required",
        ] {
            let statements = format!("{assert}\n        $this->assertInstanceOf(SomeException::class, $error);");
            assert_statements(&statements, &statements);
        }
    }

    #[test]
    fn converts_before_an_assert_of_another_class_or_variable() {
        for next in [
            "        $this->assertInstanceOf(OtherException::class, $error);",
            "        $this->assertInstanceOf(SomeException::class, $other);",
        ] {
            assert_statements(
                &format!("        $this->assertNotNull($error);\n{next}"),
                &format!("        $this->assertInstanceOf(\\App\\SomeException::class, $error);\n{next}"),
            );
        }
    }

    #[test]
    fn turns_static_calls() {
        assert_rule(
            &AssertEmptyNullableObjectToAssertInstanceof::default(),
            r"<?php
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $someObject = mt_rand(0, 1) ? new SomeTypeObject() : null;
        self::assertNotNull($someObject);
        static::assertNotEmpty($someObject);
        Other::assertNotNull($someObject);
    }
}
",
            r"<?php
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $someObject = mt_rand(0, 1) ? new SomeTypeObject() : null;
        self::assertInstanceOf(\SomeTypeObject::class, $someObject);
        static::assertInstanceOf(\SomeTypeObject::class, $someObject);
        Other::assertNotNull($someObject);
    }
}
",
        );
    }

    #[test]
    fn keeps_assertnotempty_on_a_countable() {
        assert_rule(
            &AssertEmptyNullableObjectToAssertInstanceof::default(),
            r"<?php
class Items implements \Countable {}
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test(?Items $items, ?\ArrayObject $others)
    {
        $this->assertNotEmpty($items);
        $this->assertNotEmpty($others);
        $this->assertNotNull($items);
    }
}
",
            r"<?php
class Items implements \Countable {}
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test(?Items $items, ?\ArrayObject $others)
    {
        $this->assertNotEmpty($items);
        $this->assertNotEmpty($others);
        $this->assertInstanceOf(\Items::class, $items);
    }
}
",
        );
    }

    #[test]
    fn reads_a_method_return_declared_in_another_file() {
        let source = r"<?php
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $action = new Action();
        $response = $action->getResponse();
        self::assertNotNull($response);
        self::assertNotEmpty($action->getItems());
    }
}
";
        let sources = [
            "<?php class Action { public function getResponse(): ?Response {} public function getItems(): ?Items {} }",
            "<?php class Items implements \\Countable {}",
            source,
        ];
        let mut classes = registry(&sources);
        classes.set_signatures(Arc::new(collector(&sources)));
        assert_rule(
            &AssertEmptyNullableObjectToAssertInstanceof::default().with_class_registry(Arc::new(classes)),
            source,
            &source.replace(
                "self::assertNotNull($response)",
                r"self::assertInstanceOf(\Response::class, $response)",
            ),
        );
    }
}
