//! Turns `$this->assertTrue($value instanceof Foo)` into
//! `$this->assertInstanceOf(Foo::class, $value)`, and
//! `$this->assertSame(Foo::class, get_class($value))` likewise; assertFalse()
//! and assertNotSame() become assertNotInstanceOf().

use std::sync::Arc;

use php_parser::ast::{Arena, Node};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::phpunit::{AssertCall, TestClasses, class_constant, movable};

/// Replaces instanceof and get_class() assertions with assertInstanceOf().
#[derive(Default)]
pub struct AssertInstanceOfComparison {
    class_registry: Option<Arc<Registry>>,
}

impl AssertInstanceOfComparison {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for AssertInstanceOfComparison {
    fn name(&self) -> &'static str {
        "assert-instance-of-comparison"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["get_class", "instanceof"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        test_classes.inspect_assert_calls(arena, root, &mut |call| {
            if call.is_name(&["assertSame", "assertEquals"]) {
                changed |= refactor_get_class(call, "assertInstanceOf");
            } else if call.is_name(&["assertNotSame", "assertNotEquals"]) {
                changed |= refactor_get_class(call, "assertNotInstanceOf");
            } else if call.is_name(&["assertTrue"]) {
                changed |= refactor_instance_of(arena, call, "assertInstanceOf");
            } else if call.is_name(&["assertFalse"]) {
                changed |= refactor_instance_of(arena, call, "assertNotInstanceOf");
            }
        });
        changed
    }
}

fn refactor_get_class(call: &mut AssertCall<'_, '_>, method: &str) -> bool {
    let Some(arguments) = call.arguments() else {
        return false;
    };
    if arguments.len() < 2 {
        return false;
    }
    let Some(get_class) = funccall::named(arguments[1], "get_class", 1) else {
        return false;
    };
    if !get_class.args.iter().flatten().all(movable) {
        return false;
    }
    if call.set_arguments_with(|mut expressions| {
        if let Node::ExprFunctionCall(get_class) = expressions.remove(1) {
            expressions.splice(1..1, funccall::take_argument_expressions(get_class));
        }
        expressions
    }) {
        call.rename(method);
        return true;
    }
    false
}

fn refactor_instance_of<'a>(arena: &'a Arena, call: &mut AssertCall<'_, 'a>, method: &str) -> bool {
    let Some(arguments) = call.arguments() else {
        return false;
    };
    let Some(Node::ExprInstanceOf(instance_of)) = arguments.first() else {
        return false;
    };
    // None keeps the variable of `$value instanceof $class`
    let class_name = match &instance_of.class {
        Some(class @ Node::ExprVariable(_)) => {
            if !movable(class) {
                return false;
            }
            None
        }
        Some(class @ (Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_))) => {
            let Some(resolved) = resolved_name(class) else {
                return false;
            };
            if ["self", "static", "parent"]
                .iter()
                .any(|keyword| resolved.eq_ignore_ascii_case(keyword))
            {
                return false;
            }
            Some(resolved)
        }
        _ => return false,
    };
    if instance_of.expr.is_none() {
        return false;
    }
    if call.set_arguments_with(|mut expressions| {
        if let Node::ExprInstanceOf(instance_of) = expressions.remove(0) {
            let class = match class_name {
                Some(class_name) => Some(class_constant(arena, class_name)),
                None => instance_of.class.take(),
            };
            expressions.splice(0..0, class.into_iter().chain(instance_of.expr.take()));
        }
        expressions
    }) {
        call.rename(method);
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn turns_asserttrue_instanceof_into_assertinstanceof() {
        assert_rule(
            &AssertInstanceOfComparison::default(),
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertTrue($something instanceof Foo);\n    }\n}\n",
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertInstanceOf(\\Foo::class, $something);\n    }\n}\n",
        );
    }

    #[test]
    fn keeps_a_variable_class() {
        assert_rule(
            &AssertInstanceOfComparison::default(),
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertFalse($something instanceof $className);\n    }\n}\n",
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertNotInstanceOf($className, $something);\n    }\n}\n",
        );
    }

    #[test]
    fn turns_assertsame_against_get_class_into_assertinstanceof() {
        assert_rule(
            &AssertInstanceOfComparison::default(),
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        self::assertSame('stdClass', get_class($something));\n    }\n}\n",
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        self::assertInstanceOf('stdClass', $something);\n    }\n}\n",
        );
    }

    #[test]
    fn skips_get_class_as_the_expected_value() {
        assert_rule(
            &AssertInstanceOfComparison::default(),
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertSame(get_class($something), 'stdClass');\n    }\n}\n",
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertSame(get_class($something), 'stdClass');\n    }\n}\n",
        );
    }

    #[test]
    fn skips_instanceof_self() {
        assert_rule(
            &AssertInstanceOfComparison::default(),
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertTrue($something instanceof self);\n    }\n}\n",
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertTrue($something instanceof self);\n    }\n}\n",
        );
    }
}
