//! Turns `$this->assertTrue(!$value)` into `$this->assertFalse($value)`, and
//! `assertFalse(!$value)` into `assertTrue($value)`.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::phpunit::{inspect_assert_calls, movable};

/// Drops the `!` of an assertTrue()/assertFalse() argument by flipping the
/// assertion.
pub struct AssertNotOperator;

impl Rule for AssertNotOperator {
    fn name(&self) -> &'static str {
        "assert-not-operator"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["asserttrue", "assertfalse"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        inspect_assert_calls(context.arena, root, &mut |call| {
            let opposite = if call.is_name(&["assertTrue"]) {
                "assertFalse"
            } else if call.is_name(&["assertFalse"]) {
                "assertTrue"
            } else {
                return;
            };
            let Some(arguments) = call.arguments() else {
                return;
            };
            let Some(Node::ExprBooleanNot(negation)) = arguments.first() else {
                return;
            };
            if !negation
                .expr
                .as_ref()
                .is_some_and(|inner| movable(without_brackets(inner)))
            {
                return;
            }
            if call.set_arguments_with(|mut expressions| {
                if let Some(inner) = negated(expressions.remove(0)) {
                    expressions.insert(0, inner);
                }
                expressions
            }) {
                call.rename(opposite);
                changed = true;
            }
        });
        changed
    }
}

fn without_brackets<'t, 'a>(mut node: &'t Node<'a>) -> &'t Node<'a> {
    while let Node::ExprBrackets(brackets) = node
        && let Some(inner) = &brackets.expr
    {
        node = inner;
    }
    node
}

/// Moves the negated expression out of a `!`, through any brackets around it.
fn negated<'a>(node: Node<'a>) -> Option<Node<'a>> {
    let Node::ExprBooleanNot(negation) = node else {
        return None;
    };
    let mut inner = negation.expr.take()?;
    loop {
        match inner {
            Node::ExprBrackets(brackets) if brackets.expr.is_some() => inner = brackets.expr.take()?,
            _ => return Some(inner),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn flips_asserttrue_of_a_negation() {
        assert_rule(
            &AssertNotOperator,
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertTrue(!$value);\n    }\n}\n",
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertFalse($value);\n    }\n}\n",
        );
    }

    #[test]
    fn flips_assertfalse_and_drops_the_brackets() {
        assert_rule(
            &AssertNotOperator,
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertFalse(! ($value === false));\n    }\n}\n",
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertTrue($value === false);\n    }\n}\n",
        );
    }

    #[test]
    fn keeps_the_message_of_a_static_call() {
        assert_rule(
            &AssertNotOperator,
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        self::assertTrue(!$value, 'message');\n    }\n}\n",
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        self::assertFalse($value, 'message');\n    }\n}\n",
        );
    }

    #[test]
    fn skips_a_call_outside_a_test_case() {
        assert_rule(
            &AssertNotOperator,
            "<?php\nfinal class SomeService {\n    public function run() {\n        $this->assertTrue(!$value);\n    }\n}\n",
            "<?php\nfinal class SomeService {\n    public function run() {\n        $this->assertTrue(!$value);\n    }\n}\n",
        );
    }

    #[test]
    fn skips_a_comment_before_the_operand() {
        assert_rule(
            &AssertNotOperator,
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertTrue(! /* why */ $value);\n    }\n}\n",
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    public function test() {\n        $this->assertTrue(! /* why */ $value);\n    }\n}\n",
        );
    }
}
