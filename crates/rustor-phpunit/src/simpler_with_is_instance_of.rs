//! Replaces a `with()` callback that only checks the argument's class with the
//! `isInstanceOf()` constraint, which says the same and reports a clearer
//! failure.

use std::sync::Arc;

use php_parser::ast::{Arena, Argument, ExprClassConstFetch, IntoNode, Node};
use php_parser::token::TokenId;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall::is_constant;
use rustor_base::rule::internal::nodeutil::{identifier, identifier_name, move_leading_trivia};
use rustor_base::rule::internal::nodewalk::clone;
use rustor_base::rule::internal::phpunit::{TestClasses, call_arguments, is_test_case_call, new_call_like};
use rustor_base::rule::internal::tokens;

/// Replaces `->with($this->callback(function ($arg): bool { return $arg
/// instanceof Foo; }))` with `->with($this->isInstanceOf(Foo::class))` inside
/// a test case. The closure must check its sole parameter, either by a
/// returned instanceof or by an assertInstanceOf() followed by `return true;`.
#[derive(Default)]
pub struct SimplerWithIsInstanceOf {
    class_registry: Option<Arc<Registry>>,
}

impl SimplerWithIsInstanceOf {
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for SimplerWithIsInstanceOf {
    fn name(&self) -> &'static str {
        "simpler-with-is-instance-of"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["instanceof"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        test_classes.inspect_bodies(root, &mut |node| {
            if !matches!(node, Node::ExprMethodCall(_)) || call_arguments(node, &["with"]).is_none() {
                return true;
            }
            let Node::ExprMethodCall(call) = node else {
                return true;
            };
            for argument in call.args.iter_mut().flatten() {
                let Node::Argument(argument) = argument else {
                    continue;
                };
                if argument.name.is_some() || argument.variadic_tkn.is_some() {
                    continue;
                }
                let Some(expr) = argument.expr.as_ref() else {
                    continue;
                };
                let Some(class_name) = callback_checked_class(arena, expr) else {
                    continue;
                };
                let mut replacement = new_call_like(arena, expr, "isInstanceOf", vec![class_name]);
                move_leading_trivia(arena, expr, &mut replacement);
                argument.expr = Some(replacement);
                changed = true;
            }
            true
        });
        changed
    }
}

/// Matches `$this->callback(function ($arg) { ... })` whose closure only
/// checks the class of $arg, and returns that class as an expression.
fn callback_checked_class<'a>(arena: &'a Arena, expr: &Node<'a>) -> Option<Node<'a>> {
    if !is_test_case_call(expr, true) {
        return None;
    }
    let [Node::Argument(argument)] = call_arguments(expr, &["callback"])? else {
        return None;
    };
    if !is_plain(argument) {
        return None;
    }
    let Some(Node::ExprClosure(closure)) = &argument.expr else {
        return None;
    };
    let [Node::Parameter(parameter)] = closure.params.as_deref().unwrap_or_default() else {
        return None;
    };
    if parameter.variadic_tkn.is_some() || parameter.ampersand_tkn.is_some() {
        return None;
    }
    let parameter_name = variable_name(parameter.var.as_ref())?;

    match closure.stmts.as_deref().unwrap_or_default() {
        [Node::StmtReturn(returned)] => {
            let Some(Node::ExprInstanceOf(instance_of)) = &returned.expr else {
                return None;
            };
            if variable_name(instance_of.expr.as_ref())? != parameter_name {
                return None;
            }
            match &instance_of.class {
                Some(class @ (Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_))) => {
                    Some(class_constant(arena, clone(arena, class)))
                }
                _ => None,
            }
        }
        [Node::StmtExpression(statement), Node::StmtReturn(returned)] => {
            let assert = statement.expr.as_ref()?;
            if !is_test_case_call(assert, true) {
                return None;
            }
            let [Node::Argument(class_argument), Node::Argument(checked_argument)] =
                call_arguments(assert, &["assertInstanceOf"])?
            else {
                return None;
            };
            if class_argument.name.is_some() || checked_argument.name.is_some() || class_argument.variadic_tkn.is_some()
            {
                return None;
            }
            if variable_name(checked_argument.expr.as_ref())? != parameter_name {
                return None;
            }
            if !returned
                .expr
                .as_ref()
                .is_some_and(|returned| is_constant(returned, "true"))
            {
                return None;
            }
            class_argument.expr.as_ref().map(|class| clone(arena, class))
        }
        _ => None,
    }
}

fn is_plain(argument: &Argument<'_>) -> bool {
    argument.name.is_none() && argument.variadic_tkn.is_none()
}

fn variable_name(node: Option<&Node<'_>>) -> Option<String> {
    let Some(Node::ExprVariable(variable)) = node else {
        return None;
    };
    let Some(Node::Identifier(_)) = &variable.name else {
        return None;
    };
    identifier_name(variable.name.as_ref()).map(str::to_lowercase)
}

/// Builds `Name::class` from a class name node.
fn class_constant<'a>(arena: &'a Arena, name: Node<'a>) -> Node<'a> {
    ExprClassConstFetch {
        class: Some(name),
        double_colon_tkn: Some(tokens::token(arena, TokenId::T_PAAMAYIM_NEKUDOTAYIM, "::")),
        r#const: Some(identifier(arena, TokenId::T_CLASS, "class")),
        ..Default::default()
    }
    .node(arena)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn replaces_a_returned_instanceof() {
        assert_rule(
            &SimplerWithIsInstanceOf::default(),
            "<?php\nfinal class SomeFile extends TestCase\n{\n    public function test()\n    {\n        $someMock->expects($this->any())\n            ->method('trans')\n            ->with($this->callback(function ($args): bool {\n                return $args instanceof \\stdClass;\n            }));\n    }\n}",
            "<?php\nfinal class SomeFile extends TestCase\n{\n    public function test()\n    {\n        $someMock->expects($this->any())\n            ->method('trans')\n            ->with($this->isInstanceOf(\\stdClass::class));\n    }\n}",
        );
    }

    #[test]
    fn replaces_assertinstanceof_callbacks_in_every_argument() {
        assert_rule(
            &SimplerWithIsInstanceOf::default(),
            "<?php\nfinal class MultipleWithArgs extends TestCase\n{\n    public function test()\n    {\n        $someMock->expects($this->any())\n            ->method('dispatch')\n            ->with($this->callback(function ($event): bool {\n                $this->assertInstanceOf(\\stdClass::class, $event);\n                return true;\n            }), $this->callback(function ($name): bool {\n                $this->assertInstanceOf(\\Stringable::class, $name);\n                return true;\n            }));\n    }\n}",
            "<?php\nfinal class MultipleWithArgs extends TestCase\n{\n    public function test()\n    {\n        $someMock->expects($this->any())\n            ->method('dispatch')\n            ->with($this->isInstanceOf(\\stdClass::class), $this->isInstanceOf(\\Stringable::class));\n    }\n}",
        );
    }

    #[test]
    fn skips_a_different_assert() {
        assert_rule(
            &SimplerWithIsInstanceOf::default(),
            "<?php\nfinal class SkipDifferentAssert extends TestCase\n{\n    public function test()\n    {\n        $someMock->with($this->callback(function ($args): bool {\n            $this->assertCount(50, $args);\n            return true;\n        }));\n    }\n}",
            "<?php\nfinal class SkipDifferentAssert extends TestCase\n{\n    public function test()\n    {\n        $someMock->with($this->callback(function ($args): bool {\n            $this->assertCount(50, $args);\n            return true;\n        }));\n    }\n}",
        );
    }

    #[test]
    fn skips_a_check_on_another_variable_or_a_callback_returning_false() {
        assert_rule(
            &SimplerWithIsInstanceOf::default(),
            "<?php\nfinal class SkipOther extends TestCase\n{\n    public function test()\n    {\n        $someMock->with($this->callback(function ($args): bool {\n            return $other instanceof \\stdClass;\n        }), $this->callback(function ($args): bool {\n            $this->assertInstanceOf(\\stdClass::class, $args);\n            return false;\n        }));\n    }\n}",
            "<?php\nfinal class SkipOther extends TestCase\n{\n    public function test()\n    {\n        $someMock->with($this->callback(function ($args): bool {\n            return $other instanceof \\stdClass;\n        }), $this->callback(function ($args): bool {\n            $this->assertInstanceOf(\\stdClass::class, $args);\n            return false;\n        }));\n    }\n}",
        );
    }

    #[test]
    fn replaces_static_calls() {
        assert_rule(
            &SimplerWithIsInstanceOf::default(),
            r"<?php
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $mock->with(self::callback(static function ($type): bool {
            self::assertInstanceOf(\stdClass::class, $type);
            return true;
        }), static::callback(function ($type): bool {
            return $type instanceof \stdClass;
        }), Other::callback(function ($type): bool {
            return $type instanceof \stdClass;
        }));
    }
}
",
            r"<?php
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $mock->with(self::isInstanceOf(\stdClass::class), static::isInstanceOf(\stdClass::class), Other::callback(function ($type): bool {
            return $type instanceof \stdClass;
        }));
    }
}
",
        );
    }
}
