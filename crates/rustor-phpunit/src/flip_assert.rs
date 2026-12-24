//! Swaps the arguments of `assertSame($result, 'expected')` and its kin when
//! the expected literal sits in the actual slot, so PHPUnit reports the values
//! the right way round.

use std::sync::Arc;

use php_parser::ast::{Arena, ExprArray, ExprNew, Node};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg;
use rustor_base::rule::internal::classscope;
use rustor_base::rule::internal::classscope::Kind;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{leading_token, set_leading_trivia, token_text};
use rustor_base::rule::internal::phpunit::{TestClasses, array_items, call_of};

/// The asserts taking the expected value first.
const FLIPPED_ASSERTS: [&str; 10] = [
    "assertSame",
    "assertNotSame",
    "assertNotEquals",
    "assertEquals",
    "assertEqualsCanonicalizing",
    "assertNotEqualsCanonicalizing",
    "assertEqualsIgnoringCase",
    "assertNotEqualsIgnoringCase",
    "assertEqualsWithDelta",
    "assertNotEqualsWithDelta",
];

/// Puts the expected value of an assert first.
#[derive(Default)]
pub struct FlipAssert {
    class_registry: Option<Arc<Registry>>,
}

impl FlipAssert {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for FlipAssert {
    fn name(&self) -> &'static str {
        "flip-assert"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["assert"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let mut changed = false;
        classscope::walk_mut(root, &|class| test_classes.is_test_case(class), &mut |node, scope| {
            let in_test_case = scope.kind == Kind::Class && scope.class == Some(true);
            if test_classes
                .call_name(node, in_test_case)
                .is_some_and(|name| FLIPPED_ASSERTS.contains(&name))
            {
                changed |= flip_if_needed(context.arena, node);
            }
            true
        });
        changed
    }
}

/// Whether it swapped the arguments.
fn flip_if_needed<'a>(arena: &'a Arena, call: &mut Node<'a>) -> bool {
    let Some(parts) = call_of(call) else {
        return false;
    };
    let Some(arguments) = parts.args.as_deref_mut() else {
        return false;
    };
    let needed = match callarg::positional_arguments(arguments) {
        Some(positional) if positional.len() >= 2 => {
            is_flip_needed(positional[0].expr.as_ref(), positional[1].expr.as_ref())
        }
        _ => false,
    };
    if !needed {
        return false;
    }
    // each takes the other's leading trivia
    let first_leading = leading_token(&arguments[0]).map(|token| token.free_floating);
    let second_leading = leading_token(&arguments[1]).map(|token| token.free_floating);
    if let (Some(first_leading), Some(second_leading)) = (first_leading, second_leading) {
        set_leading_trivia(arena, &mut arguments[0], second_leading);
        set_leading_trivia(arena, &mut arguments[1], first_leading);
    }
    arguments.swap(0, 1);
    true
}

fn is_flip_needed(first: Option<&Node<'_>>, second: Option<&Node<'_>>) -> bool {
    if is_expected_value(first, false) {
        return false;
    }
    // e.g. assertSame($expectedKeys, SomeClass::KEYS)
    if is_named_expected(first) {
        return false;
    }
    if is_expected_value(second, false) {
        return true;
    }
    // e.g. assertSame($object->getValues(), [$a, $b])
    matches!(unwrap(second), Some(Node::ExprArray(array)) if is_computed(first) && is_literal_array(array, true))
}

/// `$expected`, `$expectedKeys['id']`, `$this->expectedIds` or `self::$expected`.
fn is_named_expected(expr: Option<&Node<'_>>) -> bool {
    let name = match unwrap(expr) {
        Some(Node::ExprArrayDimFetch(fetch)) => return is_named_expected(fetch.var.as_ref()),
        Some(variable @ Node::ExprVariable(_)) => token_text(variable),
        Some(Node::ExprPropertyFetch(fetch)) => identifier_name(fetch.prop.as_ref()).unwrap_or_default().to_string(),
        Some(Node::ExprStaticPropertyFetch(fetch)) => fetch.prop.as_ref().map(token_text).unwrap_or_default(),
        _ => return false,
    };
    name.trim_start_matches('$').starts_with("expected")
}

fn is_expected_value(expr: Option<&Node<'_>>, allow_variables: bool) -> bool {
    let expr = unwrap(expr);
    if is_scalar_value(expr) || is_enum_case_value(expr) {
        return true;
    }
    match expr {
        Some(Node::ExprVariable(_)) => allow_variables,
        Some(Node::ExprNew(new)) => is_new_with_literal_arguments(new),
        Some(Node::ExprBinaryConcat(concat)) => {
            is_expected_value(concat.left.as_ref(), false) && is_expected_value(concat.right.as_ref(), false)
        }
        Some(Node::ExprArray(array)) => is_literal_array(array, allow_variables),
        _ => false,
    }
}

fn is_new_with_literal_arguments(new: &ExprNew<'_>) -> bool {
    if !matches!(
        new.class,
        Some(Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_))
    ) {
        return false;
    }
    callarg::positional_arguments(new.args.as_deref().unwrap_or_default()).is_some_and(|arguments| {
        arguments
            .iter()
            .all(|argument| is_expected_value(argument.expr.as_ref(), false))
    })
}

fn is_literal_array(array: &ExprArray<'_>, allow_variables: bool) -> bool {
    array_items(array).iter().all(|item| {
        let Node::ExprArrayItem(item) = item else {
            return false;
        };
        if item.ellipsis_tkn.is_some() || item.ampersand_tkn.is_some() || item.val.is_none() {
            return false;
        }
        if item.key.is_some() && !is_expected_value(item.key.as_ref(), allow_variables) {
            return false;
        }
        is_expected_value(item.val.as_ref(), allow_variables)
    })
}

fn is_computed(expr: Option<&Node<'_>>) -> bool {
    matches!(
        unwrap(expr),
        Some(
            Node::ExprMethodCall(_)
                | Node::ExprStaticCall(_)
                | Node::ExprFunctionCall(_)
                | Node::ExprPropertyFetch(_)
                | Node::ExprStaticPropertyFetch(_)
                | Node::ExprNullsafeMethodCall(_)
                | Node::ExprNullsafePropertyFetch(_)
                | Node::ExprArrayDimFetch(_)
        )
    )
}

/// `Status::Active->value` or `Status::Active->name`.
fn is_enum_case_value(expr: Option<&Node<'_>>) -> bool {
    let Some(Node::ExprPropertyFetch(fetch)) = expr else {
        return false;
    };
    if !matches!(identifier_name(fetch.prop.as_ref()), Some("value" | "name")) {
        return false;
    }
    let Some(Node::ExprClassConstFetch(constant)) = &fetch.var else {
        return false;
    };
    identifier_name(constant.r#const.as_ref()).is_some_and(|name| !name.eq_ignore_ascii_case("class"))
}

fn is_scalar_value(expr: Option<&Node<'_>>) -> bool {
    match expr {
        Some(Node::ExprUnaryMinus(minus)) => is_scalar_value(unwrap(minus.expr.as_ref())),
        Some(
            Node::ScalarString(_)
            | Node::ScalarLnumber(_)
            | Node::ScalarDnumber(_)
            | Node::ScalarMagicConstant(_)
            | Node::ExprConstFetch(_)
            | Node::ExprClassConstFetch(_),
        ) => true,
        // a string with a variable, like "$result", can be the actual value
        Some(Node::ScalarHeredoc(heredoc)) => heredoc
            .parts
            .iter()
            .flatten()
            .all(|part| matches!(part, Node::ScalarEncapsedStringPart(_))),
        _ => false,
    }
}

fn unwrap<'t, 'a>(mut expr: Option<&'t Node<'a>>) -> Option<&'t Node<'a>> {
    while let Some(Node::ExprBrackets(brackets)) = expr {
        expr = brackets.expr.as_ref();
    }
    expr
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::FlipAssert;
    use rustor_base::testing::{assert_rule, registry};

    const TEMPLATE: &str = "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test()\n    {\n        BODY\n    }\n}\n";

    #[test]
    fn flips() {
        let cases = [
            (
                r"$this->assertSame($result, 'expected');",
                r"$this->assertSame('expected', $result);",
            ),
            (
                r"$this->assertEqualsWithDelta($result, 1.5, 0.01);",
                r"$this->assertEqualsWithDelta(1.5, $result, 0.01);",
            ),
            (
                r"$this->assertSame($result, null); $this->assertSame($result->getOffset(), -1); $this->assertSame($result->getPath(), __DIR__ . '/fixture.json');",
                r"$this->assertSame(null, $result); $this->assertSame(-1, $result->getOffset()); $this->assertSame(__DIR__ . '/fixture.json', $result->getPath());",
            ),
            (
                r"$this->assertSame($result->status, Status::Active->value); $this->assertEquals($result, new Money(100, Currency::EUR));",
                r"$this->assertSame(Status::Active->value, $result->status); $this->assertEquals(new Money(100, Currency::EUR), $result);",
            ),
            (
                r"$this->assertEquals($model->value, ['transformations' => $transformations]);",
                r"$this->assertEquals(['transformations' => $transformations], $model->value);",
            ),
            (
                r#"$this->assertSame("$result", 'expected');"#,
                r#"$this->assertSame('expected', "$result");"#,
            ),
            (
                "$this->assertSame($result, <<<TEXT\nexpected\nTEXT);",
                "$this->assertSame(<<<TEXT\nexpected\nTEXT, $result);",
            ),
            (
                r"\PHPUnit\Framework\Assert::assertSame($result, 'expected');",
                r"\PHPUnit\Framework\Assert::assertSame('expected', $result);",
            ),
        ];
        for (body, expected) in cases {
            assert_rule(
                &FlipAssert::default(),
                &TEMPLATE.replacen("BODY", body, 1),
                &TEMPLATE.replacen("BODY", expected, 1),
            );
        }
    }

    #[test]
    fn keeps() {
        let bodies = [
            r"$this->assertSame('expected', $result); $this->assertSame('some text', 'expected');",
            r"$this->assertSame($result, [$model->x, $model->y]);",
            r"$this->assertSame($result->getId(), 'id-' . $id); $this->assertEquals($result, new Money($amount));",
            r"$this->assertSame(expected: $result->ids(), actual: [1, 2]);",
            r#"$this->assertSame($expected, "$result"); $this->assertEquals($expected[0], "$result[0]");"#,
            r"$this->assertSame($expected, Config::KEYS); $this->assertSame($expectedItems['keys'], Config::KEYS);",
            r"$this->assertSame($this->expectedKeys, Config::KEYS); $this->assertSame(self::$expectedKeys, Config::KEYS);",
            "$this->assertSame($expected, <<<TEXT\n$result\nTEXT);",
        ];
        for body in bodies {
            let source = TEMPLATE.replacen("BODY", body, 1);
            assert_rule(&FlipAssert::default(), &source, &source);
        }
    }

    #[test]
    fn skips_non_test_class() {
        let source = TEMPLATE
            .replacen(" extends \\PHPUnit\\Framework\\TestCase", "", 1)
            .replacen("BODY", r"$this->assertSame($result, 'expected');", 1);
        assert_rule(&FlipAssert::default(), &source, &source);
    }

    #[test]
    fn keeps_a_needle_and_haystack() {
        let body = r"$this->assertStringContainsString($needle, 'foo bar baz');";
        let source = TEMPLATE.replacen("BODY", body, 1);
        assert_rule(&FlipAssert::default(), &source, &source);
    }

    #[test]
    fn applies_to_test_case_of_project_base_class() {
        let base = "<?php\nabstract class Base_Test extends \\PHPUnit\\Framework\\TestCase\n{\n}\n";
        let template = "<?php\nfinal class SomeTest extends Base_Test\n{\n    public function test()\n    {\n        BODY\n    }\n}\n";
        let source = template.replacen("BODY", r"$this->assertSame($result, 'expected');", 1);
        let rule = FlipAssert::default().with_class_registry(Arc::new(registry(&[base, &source])));
        assert_rule(
            &rule,
            &source,
            &template.replacen("BODY", r"$this->assertSame('expected', $result);", 1),
        );
        assert_rule(&FlipAssert::default(), &source, &source);
    }
}
