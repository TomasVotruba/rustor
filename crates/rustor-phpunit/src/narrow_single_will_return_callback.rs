//! Narrows a mock's `->willReturnCallback(function (...$parameters) use ($matcher) {
//! match ($matcher->getInvocationCount()) { 1 => $this->assertSame([1], $parameters) }; })`
//! that checks only the first call to `->with(1)`, and a following `return
//! match (...) { 1 => $value }` to `->willReturn($value)`.
//!
//! The assert must compare against the closure's sole variadic parameter, so
//! the expected list maps onto with() one argument per parameter. The expected
//! and returned values move out of the closure, so they may read only the
//! variables it captures by value, and the returned value must read the same on
//! every call, as willReturn() evaluates it once.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Arena, ExprClosure, ExprMethodCall, ExprVariable, IntoNode, Node};
use php_parser::token::TokenId;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::positional_arguments;
use rustor_base::rule::internal::classscope::walk;
use rustor_base::rule::internal::nodeutil::{identifier, identifier_name, text};
use rustor_base::rule::internal::nodewalk::{inspect, replace};
use rustor_base::rule::internal::phpunit::{TestClasses, array_items, call_of, rename_call, wrap_arguments};
use rustor_base::rule::internal::tokens;

/// Narrows a first-call-only willReturnCallback() to with() and willReturn().
#[derive(Default)]
pub struct NarrowSingleWillReturnCallback {
    class_registry: Option<Arc<Registry>>,
}

impl NarrowSingleWillReturnCallback {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for NarrowSingleWillReturnCallback {
    fn name(&self) -> &'static str {
        "narrow-single-will-return-callback"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["willreturncallback"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut narrowed = HashSet::new();
        {
            let root: &Node<'a> = root;
            let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
            walk(root, &mut |node, scope| {
                if let Node::ExprMethodCall(call) = node
                    && test_classes.in_test_case(scope)
                    && can_narrow(call, &test_classes, test_classes.in_test_case(scope))
                {
                    narrowed.insert(&**call as *const ExprMethodCall<'_> as usize);
                }
                true
            });
        }
        if narrowed.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        replace(root, &mut |node| {
            let Node::ExprMethodCall(call) = node else {
                return None;
            };
            // the replacement wraps the call it stands for, so it is offered once
            if !narrowed.remove(&(&**call as *const ExprMethodCall<'_> as usize)) {
                return None;
            }
            changed = true;
            let returned = narrow(arena, node)?;
            let call = std::mem::replace(node, ExprVariable::default().node(arena));
            Some(will_return(arena, call, returned))
        });
        changed
    }
}

/// Whether the call is a willReturnCallback() to narrow.
fn can_narrow(call: &ExprMethodCall<'_>, test_classes: &TestClasses, in_test_case: bool) -> bool {
    if identifier_name(call.method.as_ref()) != Some("willReturnCallback") {
        return false;
    }
    let Some(arguments) = positional_arguments(call.args.as_deref().unwrap_or_default()) else {
        return false;
    };
    let [argument] = arguments.as_slice() else {
        return false;
    };
    let Some(Node::ExprClosure(closure)) = &argument.expr else {
        return false;
    };
    let statements = closure.stmts.as_deref().unwrap_or_default();
    if statements.is_empty() || statements.len() > 2 {
        return false;
    }
    let Some(parameters) = variadic_param(closure) else {
        return false;
    };
    let Some(captured) = captured_variables(closure) else {
        return false;
    };

    let Node::StmtExpression(expression) = &statements[0] else {
        return false;
    };
    let Some(assert_body) = expression.expr.as_ref().and_then(sole_first_call_arm) else {
        return false;
    };
    if !matches!(
        test_classes.call_name(assert_body, in_test_case),
        Some("assertSame" | "assertEquals")
    ) {
        return false;
    }
    let assert_arguments = match assert_body {
        Node::ExprMethodCall(assert) => assert.args.as_deref(),
        Node::ExprStaticCall(assert) => assert.args.as_deref(),
        _ => None,
    };
    let Some(assert_arguments) = positional_arguments(assert_arguments.unwrap_or_default()) else {
        return false;
    };
    let [expected, compared] = assert_arguments.as_slice() else {
        return false;
    };
    if compared.expr.as_ref().and_then(variable_name) != Some(parameters) {
        return false;
    }
    let Some(expected) = &expected.expr else {
        return false;
    };
    if !reads_only(expected, &captured) {
        return false;
    }

    if let Some(statement) = statements.get(1) {
        let Node::StmtReturn(return_statement) = statement else {
            return false;
        };
        let Some(returned) = return_statement.expr.as_ref().and_then(sole_first_call_arm) else {
            return false;
        };
        if !is_stable_value(returned, &captured) {
            return false;
        }
    }

    match expected {
        Node::ExprArray(array) => array_items(array).iter().all(|item| {
            matches!(item, Node::ExprArrayItem(item)
                if item.key.is_none() && item.ellipsis_tkn.is_none() && item.ampersand_tkn.is_none() && item.val.is_some())
        }),
        _ => true,
    }
}

/// Turns the willReturnCallback() call into with(), handing back the value to
/// return when the closure returns one.
fn narrow<'a>(arena: &'a Arena, node: &mut Node<'a>) -> Option<Option<Node<'a>>> {
    let parts = call_of(node)?;
    let argument = parts.args.as_mut()?.first_mut()?;
    let Node::Argument(argument) = argument else {
        return None;
    };
    let Some(Node::ExprClosure(closure)) = &mut argument.expr else {
        return None;
    };
    let statements = closure.stmts.as_deref_mut()?;
    let Node::StmtExpression(expression) = &mut statements[0] else {
        return None;
    };
    let assert_body = sole_first_call_arm_mut(expression.expr.as_mut()?)?;
    let assert_arguments = call_of(assert_body)?.args.as_mut()?;
    let Node::Argument(expected) = assert_arguments.first_mut()? else {
        return None;
    };
    let expected = expected.expr.take()?;
    let returned = match statements.get_mut(1) {
        Some(Node::StmtReturn(return_statement)) => sole_first_call_arm_mut(return_statement.expr.as_mut()?)
            .map(|arm| std::mem::replace(arm, placeholder(arena))),
        _ => None,
    };

    let with_arguments: std::vec::Vec<Node<'a>> = match expected {
        Node::ExprArray(array) => array
            .items
            .take()
            .into_iter()
            .flatten()
            .filter_map(|item| match item {
                Node::ExprArrayItem(item) => item.val.take(),
                _ => None,
            })
            .collect(),
        expected => vec![expected],
    };

    let parts = call_of(node)?;
    let (args, separators) = wrap_arguments(arena, with_arguments, parts.close_parenthesis_tkn);
    *parts.args = Some(args);
    *parts.separator_tkns = Some(separators);
    rename_call(arena, node, "with");
    Some(returned)
}

/// Builds `call->willReturn(returned)`, or gives the call back without a value.
fn will_return<'a>(arena: &'a Arena, call: Node<'a>, returned: Option<Node<'a>>) -> Node<'a> {
    let Some(returned) = returned else {
        return call;
    };
    let mut close_parenthesis_tkn = Some(tokens::char_token(arena, b')'));
    let (args, separators) = wrap_arguments(arena, vec![returned], &mut close_parenthesis_tkn);
    ExprMethodCall {
        var: Some(call),
        object_operator_tkn: Some(tokens::token(arena, TokenId::T_OBJECT_OPERATOR, "->")),
        method: Some(identifier(arena, TokenId::T_STRING, "willReturn")),
        open_parenthesis_tkn: Some(tokens::char_token(arena, b'(')),
        args: Some(args),
        separator_tkns: Some(separators),
        close_parenthesis_tkn,
        ..Default::default()
    }
    .node(arena)
}

fn placeholder<'a>(arena: &'a Arena) -> Node<'a> {
    ExprVariable::default().node(arena)
}

/// The body of a `match (...) { 1 => body }`.
fn sole_first_call_arm<'t, 'a>(expr: &'t Node<'a>) -> Option<&'t Node<'a>> {
    let Node::ExprMatch(r#match) = expr else {
        return None;
    };
    let [Node::MatchArm(arm)] = r#match.arms.as_deref()? else {
        return None;
    };
    if arm.default_tkn.is_some() {
        return None;
    }
    let [Node::ScalarLnumber(number)] = arm.exprs.as_deref()? else {
        return None;
    };
    if parse_int(&text(number.value).replace('_', "")) != Some(1) {
        return None;
    }
    arm.return_expr.as_ref()
}

fn sole_first_call_arm_mut<'t, 'a>(expr: &'t mut Node<'a>) -> Option<&'t mut Node<'a>> {
    sole_first_call_arm(expr)?;
    let Node::ExprMatch(r#match) = expr else {
        return None;
    };
    let Node::MatchArm(arm) = r#match.arms.as_mut()?.first_mut()? else {
        return None;
    };
    arm.return_expr.as_mut()
}

/// Reads an integer as Go's `strconv.ParseInt(text, 0, 64)` does.
fn parse_int(value: &str) -> Option<i64> {
    let lower = value.to_ascii_lowercase();
    if let Some(digits) = lower.strip_prefix("0x") {
        return i64::from_str_radix(digits, 16).ok();
    }
    if let Some(digits) = lower.strip_prefix("0b") {
        return i64::from_str_radix(digits, 2).ok();
    }
    if let Some(digits) = lower.strip_prefix("0o") {
        return i64::from_str_radix(digits, 8).ok();
    }
    if lower.len() > 1
        && let Some(digits) = lower.strip_prefix('0')
    {
        return i64::from_str_radix(digits, 8).ok();
    }
    lower.parse().ok()
}

/// The name of the closure's sole `...$parameters`.
fn variadic_param<'a>(closure: &ExprClosure<'a>) -> Option<&'a str> {
    let [Node::Parameter(param)] = closure.params.as_deref()? else {
        return None;
    };
    if param.variadic_tkn.is_none() || param.ampersand_tkn.is_some() {
        return None;
    }
    variable_name(param.var.as_ref()?)
}

/// `$this` and the variables the closure captures by value; a by-reference
/// capture may change, so it rejects the closure.
fn captured_variables<'a>(closure: &ExprClosure<'a>) -> Option<HashSet<&'a str>> {
    let mut captured = HashSet::from(["$this"]);
    for each in closure.uses.iter().flatten() {
        let Node::ExprClosureUse(each) = each else {
            return None;
        };
        if each.ampersand_tkn.is_some() {
            return None;
        }
        if let Some(name) = each.var.as_ref().and_then(variable_name) {
            captured.insert(name);
        }
    }
    Some(captured)
}

/// Whether every variable an expression names is captured, and the expression
/// defines no closure of its own.
fn reads_only(expr: &Node<'_>, captured: &HashSet<&str>) -> bool {
    let mut only = true;
    inspect(expr, &mut |node| {
        match node {
            Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtClass(_) => only = false,
            Node::ExprVariable(_) if !variable_name(node).is_some_and(|name| captured.contains(name)) => only = false,
            _ => {}
        }
        only
    });
    only
}

/// Whether a value reads the same on every evaluation: a literal, a constant,
/// a captured variable other than `$this`, or an array of those.
fn is_stable_value(expr: &Node<'_>, captured: &HashSet<&str>) -> bool {
    match expr {
        Node::ScalarString(_) | Node::ScalarLnumber(_) | Node::ScalarDnumber(_) | Node::ExprConstFetch(_) => true,
        Node::ExprClassConstFetch(fetch) => {
            let is_name = identifier_name(fetch.r#const.as_ref()).is_some();
            is_name
                && matches!(
                    fetch.class,
                    Some(Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_) | Node::Identifier(_))
                )
        }
        Node::ExprUnaryMinus(minus) => minus
            .expr
            .as_ref()
            .is_some_and(|inner| is_stable_value(inner, captured)),
        Node::ExprVariable(_) => variable_name(expr).is_some_and(|name| name != "$this" && captured.contains(name)),
        Node::ExprArray(array) => array_items(array).iter().all(|item| {
            let Node::ExprArrayItem(item) = item else {
                return false;
            };
            if item.ellipsis_tkn.is_some() || item.ampersand_tkn.is_some() {
                return false;
            }
            let Some(value) = &item.val else {
                return false;
            };
            item.key.as_ref().is_none_or(|key| is_stable_value(key, captured)) && is_stable_value(value, captured)
        }),
        _ => false,
    }
}

fn variable_name<'a>(expr: &Node<'a>) -> Option<&'a str> {
    match expr {
        Node::ExprVariable(variable) => identifier_name(variable.name.as_ref()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::NarrowSingleWillReturnCallback;
    use rustor_base::testing::assert_rule;

    const TEST_CASE_TEMPLATE: &str = "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test()\n    {\n        BODY\n    }\n}\n";

    fn assert_body(body: &str, expected: &str) {
        assert_rule(
            &NarrowSingleWillReturnCallback::default(),
            &TEST_CASE_TEMPLATE.replacen("BODY", body, 1),
            &TEST_CASE_TEMPLATE.replacen("BODY", expected, 1),
        );
    }

    #[test]
    fn narrows_a_first_call_match_to_with() {
        assert_body(
            "$mock->expects($matcher)\n            ->method('prepare')\n            ->willReturnCallback(function (...$parameters) use ($matcher) {\n                match ($matcher->getInvocationCount()) {\n                    1 => $this->assertSame([1, 'a'], $parameters),\n                };\n            });",
            "$mock->expects($matcher)\n            ->method('prepare')\n            ->with(1, 'a');",
        );
    }

    #[test]
    fn narrows_a_returned_match_to_willreturn() {
        assert_body(
            "$mock->method('prepare')\n            ->willReturnCallback(function (...$parameters) use ($matcher): MockObject {\n                match ($matcher->getInvocationCount()) {\n                    1 => self::assertEquals([\n                        'some_value',\n                    ], $parameters),\n                };\n\n                return match ($matcher->getInvocationCount()) {\n                    1 => 4,\n                };\n            });",
            "$mock->method('prepare')\n            ->with('some_value')->willReturn(4);",
        );
    }

    #[test]
    fn keeps_several_arms() {
        assert_body(
            "$mock->willReturnCallback(function (...$parameters) use ($matcher) {\n            match ($matcher->getInvocationCount()) {\n                1 => $this->assertSame([1], $parameters),\n                2 => $this->assertSame([1], $parameters),\n            };\n        });",
            "$mock->willReturnCallback(function (...$parameters) use ($matcher) {\n            match ($matcher->getInvocationCount()) {\n                1 => $this->assertSame([1], $parameters),\n                2 => $this->assertSame([1], $parameters),\n            };\n        });",
        );
    }

    #[test]
    fn keeps_an_arm_for_another_call() {
        assert_body(
            "$mock->willReturnCallback(function (...$parameters) use ($matcher) {\n            match ($matcher->getInvocationCount()) {\n                2 => $this->assertSame([1], $parameters),\n            };\n        });",
            "$mock->willReturnCallback(function (...$parameters) use ($matcher) {\n            match ($matcher->getInvocationCount()) {\n                2 => $this->assertSame([1], $parameters),\n            };\n        });",
        );
    }

    #[test]
    fn keeps_an_assert_on_a_non_variadic_parameter() {
        assert_body(
            "$mock->willReturnCallback(function ($parameter) use ($matcher) {\n            match ($matcher->getInvocationCount()) {\n                1 => $this->assertSame([1], $parameter),\n            };\n        });",
            "$mock->willReturnCallback(function ($parameter) use ($matcher) {\n            match ($matcher->getInvocationCount()) {\n                1 => $this->assertSame([1], $parameter),\n            };\n        });",
        );
    }

    #[test]
    fn keeps_a_returned_value_built_on_each_call() {
        assert_body(
            "$mock->willReturnCallback(function (...$parameters) use ($matcher) {\n            match ($matcher->getInvocationCount()) {\n                1 => $this->assertSame([1], $parameters),\n            };\n            return match ($matcher->getInvocationCount()) {\n                1 => new Foo(),\n            };\n        });",
            "$mock->willReturnCallback(function (...$parameters) use ($matcher) {\n            match ($matcher->getInvocationCount()) {\n                1 => $this->assertSame([1], $parameters),\n            };\n            return match ($matcher->getInvocationCount()) {\n                1 => new Foo(),\n            };\n        });",
        );
    }

    #[test]
    fn skips_non_test_class() {
        let source = TEST_CASE_TEMPLATE.replacen(" extends \\PHPUnit\\Framework\\TestCase", "", 1).replacen(
            "BODY",
            "$mock->expects($matcher)\n            ->method('prepare')\n            ->willReturnCallback(function (...$parameters) use ($matcher) {\n                match ($matcher->getInvocationCount()) {\n                    1 => $this->assertSame([1, 'a'], $parameters),\n                };\n            });",
            1,
        );
        assert_rule(&NarrowSingleWillReturnCallback::default(), &source, &source);
    }
}
