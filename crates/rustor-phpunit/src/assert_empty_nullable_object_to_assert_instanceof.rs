//! Turns assertNotEmpty() or assertNotNull() on a value that is an instance of
//! one class or null into assertInstanceOf(): `$this->assertNotNull($user)`
//! becomes `$this->assertInstanceOf(\App\User::class, $user)`. The class must be
//! proven from the code: a nullable typed parameter, property or `$this` method
//! return, a property documented so in its `@var`, or a local assigned only
//! `new Foo` or `null`.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::phpunit::{TestClasses, call_name, call_positional_arguments, class_constant};
use rustor_base::rule::internal::scope::walk;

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
        let classes = nullable_classes(root, context, &test_classes);
        if classes.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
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
fn nullable_classes(root: &Node<'_>, context: &FileContext<'_>, test_classes: &TestClasses) -> HashMap<usize, String> {
    let calls = test_classes.calls(root);
    let mut classes = HashMap::new();
    if calls.is_empty() {
        return classes;
    }
    let resolver = context.file_object_types(root);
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
            classes.insert(key, class_name);
        }
    });
    classes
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
    use rustor_base::testing::assert_rule;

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
}
