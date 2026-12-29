//! Turns a mock `->with()` argument that is a `$this->callback()` closure
//! holding a sole `$this->assertSame()` against its parameter into the simpler
//! `$this->equalTo($expected)`.
//!
//! The expected value moves out of the closure, so it may only read `$this`
//! and the variables the closure captures by value - those hold the same value
//! outside it.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg;
use rustor_base::rule::internal::classscope::{self, Kind};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect, leading_token, set_leading_trivia};
use rustor_base::rule::internal::phpunit::{TestClasses, call_of, call_positional_arguments, new_call_like};

/// Replaces a single-assert callback constraint with equalTo().
#[derive(Default)]
pub struct CallbackSingleAssertToSimpler {
    class_registry: Option<Arc<Registry>>,
}

impl CallbackSingleAssertToSimpler {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for CallbackSingleAssertToSimpler {
    fn name(&self) -> &'static str {
        "callback-single-assert-to-simpler"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["callback"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let mut changed = false;
        classscope::walk_mut(root, &|class| test_classes.is_test_case(class), &mut |node, scope| {
            let in_test_case = scope.kind == Kind::Class && scope.class == Some(true);
            let Node::ExprMethodCall(call) = node else {
                return true;
            };
            if !in_test_case
                || identifier_name(call.method.as_ref()) != Some("with")
                || callarg::is_first_class_callable(call.args.as_deref().unwrap_or_default())
            {
                return true;
            }
            for argument in call.args.iter_mut().flatten() {
                let Node::Argument(argument) = argument else {
                    continue;
                };
                let Some(expr) = &mut argument.expr else {
                    continue;
                };
                let Some(index) = expected_index(expr, &test_classes, in_test_case) else {
                    continue;
                };
                let Some(expected) = take_expected(expr, index) else {
                    continue;
                };
                let leading = leading_token(expr).and_then(|token| token.free_floating);
                let mut equal_to = new_call_like(arena, expr, "equalTo", vec![expected]);
                set_leading_trivia(arena, &mut equal_to, leading);
                argument.expr = Some(equal_to);
                changed = true;
            }
            true
        });
        changed
    }
}

/// The position of the expected value among the assertSame() arguments of a
/// `$this->callback(function ($value) { $this->assertSame($expected, $value);
/// return true; })` constraint.
fn expected_index(expr: &Node<'_>, test_classes: &TestClasses, in_test_case: bool) -> Option<usize> {
    if test_classes.call_name(expr, in_test_case) != Some("callback") {
        return None;
    }
    let callback_arguments = call_positional_arguments(expr)?;
    let [callback_argument] = callback_arguments.as_slice() else {
        return None;
    };
    let Some(Node::ExprClosure(closure)) = &callback_argument.expr else {
        return None;
    };
    let Some([Node::Parameter(param)]) = closure.params.as_deref() else {
        return None;
    };
    if param.ampersand_tkn.is_some() || param.variadic_tkn.is_some() {
        return None;
    }
    let param_name = variable_name(param.var.as_ref())?;
    let mut captured = HashSet::from(["$this"]);
    for usage in closure.uses.iter().flatten() {
        let Node::ExprClosureUse(usage) = usage else {
            return None;
        };
        if usage.ampersand_tkn.is_some() {
            return None;
        }
        if let Some(name) = variable_name(usage.var.as_ref()) {
            captured.insert(name);
        }
    }

    let statements = closure.stmts.as_deref().unwrap_or_default();
    match statements {
        [_] => {}
        [_, last] if is_return_true(last) => {}
        _ => return None,
    }
    let Node::StmtExpression(expression) = &statements[0] else {
        return None;
    };
    let assert = expression.expr.as_ref()?;
    if test_classes.call_name(assert, in_test_case) != Some("assertSame") {
        return None;
    }
    let assert_arguments = call_positional_arguments(assert)?;
    if assert_arguments.len() != 2 {
        return None;
    }
    let index = if variable_name(assert_arguments[1].expr.as_ref()) == Some(param_name) {
        0
    } else if variable_name(assert_arguments[0].expr.as_ref()) == Some(param_name) {
        1
    } else {
        return None;
    };
    reads_only(assert_arguments[index].expr.as_ref()?, &captured).then_some(index)
}

/// Takes the assertSame() argument at index out of a constraint
/// [`expected_index`] matched.
fn take_expected<'a>(expr: &mut Node<'a>, index: usize) -> Option<Node<'a>> {
    let Some(Node::Argument(argument)) = call_of(expr)?.args.as_mut()?.first_mut() else {
        return None;
    };
    let Some(Node::ExprClosure(closure)) = &mut argument.expr else {
        return None;
    };
    let Some(Node::StmtExpression(expression)) = closure.stmts.as_mut()?.first_mut() else {
        return None;
    };
    let assert = call_of(expression.expr.as_mut()?)?;
    let Some(Node::Argument(argument)) = assert.args.as_mut()?.get_mut(index) else {
        return None;
    };
    argument.expr.take()
}

/// Whether every variable the expression names is captured, and the
/// expression defines no closure of its own.
fn reads_only(expr: &Node<'_>, captured: &HashSet<&str>) -> bool {
    let mut only = true;
    inspect(expr, &mut |node| {
        match node {
            Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtClass(_) => only = false,
            Node::ExprVariable(_) if !variable_name(Some(node)).is_some_and(|name| captured.contains(name)) => {
                only = false
            }
            _ => {}
        }
        only
    });
    only
}

fn is_return_true(statement: &Node<'_>) -> bool {
    matches!(statement, Node::StmtReturn(statement)
        if statement.expr.as_ref().is_some_and(|expr| funccall::is_constant(expr, "true")))
}

fn variable_name<'a>(expr: Option<&Node<'a>>) -> Option<&'a str> {
    match expr {
        Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::CallbackSingleAssertToSimpler;
    use rustor_base::testing::assert_rule;

    const TEMPLATE: &str = "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test()\n    {\n        BODY\n    }\n}\n";

    fn check(template: &str, body: &str, expected: &str) {
        assert_rule(
            &CallbackSingleAssertToSimpler::default(),
            &template.replacen("BODY", body, 1),
            &template.replacen("BODY", expected, 1),
        );
    }

    #[test]
    fn turns_a_sole_assert_same_callback_into_equal_to() {
        check(
            TEMPLATE,
            "$mock->expects($this->once())\n            ->method('add')\n            ->with($this->callback(function ($type): bool {\n                $this->assertSame(TextType::class, $type);\n                return true;\n            }));",
            "$mock->expects($this->once())\n            ->method('add')\n            ->with($this->equalTo(TextType::class));",
        );
    }

    #[test]
    fn reads_the_expected_value_from_either_side() {
        check(
            TEMPLATE,
            "$mock->with($this->callback(function ($type): void {\n            $this->assertSame($type, 'some_value');\n        }));",
            "$mock->with($this->equalTo('some_value'));",
        );
    }

    #[test]
    fn turns_every_argument() {
        check(
            TEMPLATE,
            "$mock->with($this->callback(function ($type) {\n            $this->assertSame(1, $type);\n        }), $this->callback(function ($options) use ($expected) {\n            $this->assertSame($expected, $options);\n        }));",
            "$mock->with($this->equalTo(1), $this->equalTo($expected));",
        );
    }

    #[test]
    fn keeps() {
        for body in [
            "$mock->with($this->callback(function (array $args): bool {\n            $this->assertSame('label', $args['label']);\n            return true;\n        }));",
            "$mock->with($this->callback(function ($value) use (&$download): bool {\n            $this->assertSame($value, $download);\n            return true;\n        }));",
            "$mock->with($this->callback(function ($value): bool {\n            $this->assertSame($expected, $value);\n            return true;\n        }));",
            "$mock->with($this->callback(function ($value): bool {\n            $this->assertInstanceOf(TextType::class, $value);\n            return true;\n        }), $this->callback(function ($value): bool {\n            $this->assertSame(1, $value);\n            $this->assertNotNull($value);\n            return true;\n        }));",
        ] {
            check(TEMPLATE, body, body);
        }
    }

    #[test]
    fn skips_non_test_class() {
        let template = TEMPLATE.replacen(" extends \\PHPUnit\\Framework\\TestCase", "", 1);
        let body = "$mock->expects($this->once())\n            ->method('add')\n            ->with($this->callback(function ($type): bool {\n                $this->assertSame(TextType::class, $type);\n                return true;\n            }));";
        check(&template, body, body);
    }

    #[test]
    fn turns_static_calls() {
        assert_rule(
            &CallbackSingleAssertToSimpler::default(),
            r"<?php
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $mock->with(self::callback(static function ($type): bool {
            self::assertSame('text', $type);
            return true;
        }), $this->callback(function ($options): bool {
            self::assertSame([], $options);
            return true;
        }));
    }
}
",
            r"<?php
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $mock->with(self::equalTo('text'), $this->equalTo([]));
    }
}
",
        );
    }
}
