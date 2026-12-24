//! Turns `assertTrue($a === $b)` and its siblings into the assert made for the
//! comparison, `assertSame($b, $a)`, so a failure reports both values.
//! assertFalse() takes the negated assert.

use std::sync::Arc;

use php_parser::ast::{Arena, Argument, IntoNode, Node};
use php_parser::token::Token;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::literalvalue;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{comment_text, leading_token, set_leading_trivia, token_comments};
use rustor_base::rule::internal::phpunit::{TestClasses, call_of, call_positional_arguments, rename_call};
use rustor_base::rule::internal::tokens;

/// The assert pair one comparison operator maps to.
struct Comparison {
    assert_true: &'static str,
    assert_false: &'static str,
    /// Set for <, <=, > and >=, whose operands always go right then left
    ordering: bool,
}

/// Replaces assertTrue()/assertFalse() of a comparison with the specific assert.
#[derive(Default)]
pub struct AssertComparisonToSpecificMethod {
    class_registry: Option<Arc<Registry>>,
}

impl AssertComparisonToSpecificMethod {
    /// Judges test cases by the project-wide class hierarchy.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for AssertComparisonToSpecificMethod {
    fn name(&self) -> &'static str {
        "assert-comparison-to-specific-method"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let mut changed = false;
        test_classes.inspect_assert_calls(context.arena, root, &mut |call| {
            let is_true = call.is_name(&["assertTrue"]);
            if is_true || call.is_name(&["assertFalse"]) {
                changed |= refactor(context.arena, call.node, is_true);
            }
        });
        changed
    }
}

/// Whether it changed the call.
fn refactor<'a>(arena: &'a Arena, call: &mut Node<'a>, is_true: bool) -> bool {
    let Some((kind, constant_first)) = matched(call) else {
        return false;
    };
    let Some(parts) = call_of(call) else {
        return false;
    };
    let Some(arguments) = parts.args.as_mut() else {
        return false;
    };
    let trivia = leading_token(&arguments[0]).and_then(|leading| leading.free_floating);
    let Node::Argument(argument) = &mut arguments[0] else {
        return false;
    };
    // the argument is taken out from here on
    let Some(compared) = argument.expr.take().and_then(without_brackets) else {
        return true;
    };
    let Some((left, right)) = operands(compared) else {
        return true;
    };
    let (mut first, mut second) = if constant_first { (left, right) } else { (right, left) };
    set_leading_trivia(arena, &mut first, trivia);
    set_leading_trivia(arena, &mut second, tokens::whitespace(arena, " "));
    argument.expr = Some(first);
    arguments.insert(
        1,
        Argument {
            expr: Some(second),
            ..Default::default()
        }
        .node(arena),
    );
    parts
        .separator_tkns
        .get_or_insert_with(|| php_parser::ast::Vec::new_in(arena))
        .insert(0, tokens::char_token(arena, b','));
    rename_call(arena, call, if is_true { kind.assert_true } else { kind.assert_false });
    true
}

/// The comparison the first argument makes, and whether its left operand goes
/// first.
fn matched(call: &Node<'_>) -> Option<(Comparison, bool)> {
    let arguments = call_positional_arguments(call)?;
    let compared = arguments.first()?.expr.as_ref()?;
    let compared = match compared {
        Node::ExprBrackets(brackets) => brackets.expr.as_ref()?,
        _ => compared,
    };
    let (left, operator, _, kind) = comparison(compared)?;
    if !token_comments(operator).is_empty() {
        return None;
    }
    let first_argument = match call {
        Node::ExprMethodCall(typed) => typed.args.as_deref()?.first()?,
        Node::ExprStaticCall(typed) => typed.args.as_deref()?.first()?,
        _ => return None,
    };
    if comment_text(first_argument) != token_comments(leading_token(first_argument)) {
        return None;
    }
    let constant_first = !kind.ordering && left.is_some_and(is_constant);
    Some((kind, constant_first))
}

fn without_brackets(node: Node<'_>) -> Option<Node<'_>> {
    match node {
        Node::ExprBrackets(brackets) => brackets.expr.take(),
        other => Some(other),
    }
}

macro_rules! comparisons {
    ($node:expr, $on_match:ident; $($variant:ident => ($true:literal, $false:literal, $ordering:literal)),* $(,)?) => {
        match $node {
            $(Node::$variant(binary) => $on_match!(binary, Comparison {
                assert_true: $true,
                assert_false: $false,
                ordering: $ordering,
            }),)*
            _ => None,
        }
    };
}

macro_rules! table {
    ($node:expr, $on_match:ident) => {
        comparisons!($node, $on_match;
            ExprBinaryIdentical => ("assertSame", "assertNotSame", false),
            ExprBinaryNotIdentical => ("assertNotSame", "assertSame", false),
            ExprBinaryEqual => ("assertEquals", "assertNotEquals", false),
            ExprBinaryNotEqual => ("assertNotEquals", "assertEquals", false),
            ExprBinaryGreater => ("assertGreaterThan", "assertLessThanOrEqual", true),
            ExprBinarySmaller => ("assertLessThan", "assertGreaterThanOrEqual", true),
            ExprBinaryGreaterOrEqual => ("assertGreaterThanOrEqual", "assertLessThan", true),
            ExprBinarySmallerOrEqual => ("assertLessThanOrEqual", "assertGreaterThan", true),
        )
    };
}

/// The operands, operator and assert pair of a comparison.
#[allow(clippy::type_complexity)]
fn comparison<'t, 'a>(
    node: &'t Node<'a>,
) -> Option<(
    Option<&'t Node<'a>>,
    Option<&'a Token<'a>>,
    Option<&'t Node<'a>>,
    Comparison,
)> {
    macro_rules! read {
        ($binary:ident, $kind:expr) => {
            Some((
                $binary.left.as_ref(),
                $binary.op_tkn,
                $binary.right.as_ref(),
                $kind,
            ))
        };
    }
    table!(node, read)
}

/// Takes the left and right operands out of a comparison.
fn operands(node: Node<'_>) -> Option<(Node<'_>, Node<'_>)> {
    macro_rules! take {
        ($binary:ident, $kind:expr) => {{
            let _ = $kind;
            Some(($binary.left.take()?, $binary.right.take()?))
        }};
    }
    table!(node, take)
}

/// A literal value, a magic constant or a `::class` fetch, the expected value
/// an equality assert takes first.
fn is_constant(expr: &Node<'_>) -> bool {
    match expr {
        Node::ScalarMagicConstant(_) => true,
        Node::ExprClassConstFetch(fetch) => {
            identifier_name(fetch.r#const.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("class"))
                // static::class is only known at runtime
                && matches!(fetch.class, Some(Node::Name(_) | Node::NameFullyQualified(_)))
        }
        _ => literalvalue::from_expr(expr).is_some(),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::AssertComparisonToSpecificMethod;
    use rustor_base::testing::{assert_rule, registry};

    fn check(source: &str, expected: &str) {
        assert_rule(&AssertComparisonToSpecificMethod::default(), source, expected);
    }

    #[test]
    fn orders_a_comparison_with_the_constant_first() {
        check(
            "<?php\nfinal class MyTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test()\n    {\n        $this->assertTrue(count($something) > 2);\n        $this->assertTrue(__DIR__ <> $something, 'message');\n        $this->assertTrue(1.0 === $something);\n        $this->assertFalse(true === in_array('foo', ['bar', 'baz'], true));\n        $this->assertTrue(['foo', 'bar'] == $something);\n        $this->assertTrue($actual === $expected);\n    }\n}",
            "<?php\nfinal class MyTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test()\n    {\n        $this->assertGreaterThan(2, count($something));\n        $this->assertNotEquals(__DIR__, $something, 'message');\n        $this->assertSame(1.0, $something);\n        $this->assertNotSame(true, in_array('foo', ['bar', 'baz'], true));\n        $this->assertEquals(['foo', 'bar'], $something);\n        $this->assertSame($expected, $actual);\n    }\n}",
        );
    }

    #[test]
    fn negates_an_assert_false_of_an_ordering() {
        check(
            "<?php\nuse PHPUnit\\Framework\\TestCase;\nfinal class SomeTest extends TestCase\n{\n    public function some(int $param)\n    {\n        self::assertFalse($param > 0);\n        self::assertFalse(10 <= $param);\n        static::assertTrue(0 >= $param);\n    }\n}",
            "<?php\nuse PHPUnit\\Framework\\TestCase;\nfinal class SomeTest extends TestCase\n{\n    public function some(int $param)\n    {\n        self::assertLessThanOrEqual(0, $param);\n        self::assertGreaterThan($param, 10);\n        static::assertGreaterThanOrEqual($param, 0);\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_non_comparison() {
        let source = "<?php\nfinal class SomeTest extends TestCase\n{\n    public function some($param)\n    {\n        $this->assertTrue($param && $other);\n        $this->assertTrue(condition: $param === 1);\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_call_outside_a_test_case() {
        let source = "<?php\nfinal class Checker\n{\n    public function some($param)\n    {\n        $this->assertTrue($param === 1);\n    }\n}";
        check(source, source);
    }

    #[test]
    fn applies_to_test_case_of_project_base_class() {
        let base = "<?php\nabstract class Base_Test extends \\PHPUnit\\Framework\\TestCase {}";
        let source = "<?php\nfinal class FooTest extends Base_Test\n{\n    public function test()\n    {\n        $this->assertTrue($actual === $expected);\n    }\n}";
        let rule = AssertComparisonToSpecificMethod::default().with_class_registry(Arc::new(registry(&[base, source])));
        assert_rule(
            &rule,
            source,
            "<?php\nfinal class FooTest extends Base_Test\n{\n    public function test()\n    {\n        $this->assertSame($expected, $actual);\n    }\n}",
        );
        check(source, source);
    }
}
