//! Replaces a withConsecutive() or willReturnOnConsecutiveCalls() given a
//! single call's worth of values with the plain with() or willReturn().

use std::sync::Arc;

use php_parser::ast::{Arena, Argument, IntoNode, Node};
use php_parser::token::TokenId;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::localcallee::is_this;
use rustor_base::rule::internal::nodewalk::{clone, comment_text, inspect};
use rustor_base::rule::internal::phpunit::{
    TestClasses, call_arguments, call_name, join_call_to_chain, rename_call, rewrite_call_in_place,
};
use rustor_base::rule::internal::tokens;

/// Replaces `->withConsecutive([$a, $b])` with `->with($a, $b)` and
/// `->willReturnOnConsecutiveCalls($value)` with `->willReturn($value)` inside
/// a test case. A `$this->equalTo($value)` item is unwrapped to `$value`, and
/// arguments given as one expression are spread: `->with(...$arguments)`.
#[derive(Default)]
pub struct SingleWithConsecutiveToWith {
    class_registry: Option<Arc<Registry>>,
}

impl SingleWithConsecutiveToWith {
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for SingleWithConsecutiveToWith {
    fn name(&self) -> &'static str {
        "single-with-consecutive-to-with"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["consecutive"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        test_classes.inspect_bodies(root, &mut |node| {
            if !matches!(node, Node::ExprMethodCall(_)) {
                return true;
            }
            let Some([Node::Argument(argument)]) =
                call_arguments(node, &["withConsecutive", "willReturnOnConsecutiveCalls"])
            else {
                return true;
            };
            if argument.name.is_some() || argument.variadic_tkn.is_some() {
                return true;
            }

            if call_name(node).is_some_and(|name| name.eq_ignore_ascii_case("willReturnOnConsecutiveCalls")) {
                if !argument.expr.as_ref().is_some_and(contains_equal_to) {
                    rename_call(arena, node, "willReturn");
                    changed = true;
                }
                return true;
            }

            let Some(values) = argument.expr.as_ref().and_then(|expr| call_values(arena, expr)) else {
                return true;
            };
            // another count of arguments makes Rector reprint the call, joined to the one before
            let reprinted = values.len() != 1;
            let arguments = values
                .into_iter()
                .map(|(value, spread)| {
                    Argument {
                        variadic_tkn: spread.then(|| tokens::token(arena, TokenId::T_ELLIPSIS, "...")),
                        expr: Some(value),
                        ..Default::default()
                    }
                    .node(arena)
                })
                .collect();
            rewrite_call_in_place(arena, node, "with", arguments);
            if reprinted {
                join_call_to_chain(arena, node);
            }
            changed = true;
            true
        });
        changed
    }
}

/// The values of a list array literal, `$this->equalTo($value)` items
/// unwrapped, each told whether it is spread; another expression is spread
/// whole. An array with keys, references or comments is declined.
fn call_values<'a>(arena: &'a Arena, expr: &Node<'a>) -> Option<Vec<(Node<'a>, bool)>> {
    if !comment_text(expr).is_empty() {
        return None;
    }
    let Node::ExprArray(array) = expr else {
        return Some(vec![(clone(arena, expr), true)]);
    };
    let mut values = Vec::new();
    for item in array.items.iter().flatten() {
        let Node::ExprArrayItem(item) = item else {
            continue;
        };
        let Some(value) = &item.val else {
            continue;
        };
        if item.key.is_some() || item.ampersand_tkn.is_some() {
            return None;
        }
        values.push((clone(arena, unwrap_equal_to(value)), item.ellipsis_tkn.is_some()));
    }
    (!values.is_empty()).then_some(values)
}

fn unwrap_equal_to<'t, 'a>(value: &'t Node<'a>) -> &'t Node<'a> {
    let Node::ExprMethodCall(call) = value else {
        return value;
    };
    if !is_this(call.var.as_ref()) {
        return value;
    }
    let Some([Node::Argument(argument)]) = call_arguments(value, &["equalTo"]) else {
        return value;
    };
    if argument.name.is_some() || argument.variadic_tkn.is_some() {
        return value;
    }
    argument.expr.as_ref().unwrap_or(value)
}

fn contains_equal_to(expr: &Node<'_>) -> bool {
    let mut found = false;
    inspect(expr, &mut |node| {
        if call_arguments(node, &["equalTo"]).is_some() {
            found = true;
        }
        !found
    });
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn unpacks_a_single_withconsecutive_call() {
        assert_rule(
            &SingleWithConsecutiveToWith::default(),
            "<?php\nfinal class RepeatedSame extends TestCase\n{\n    public function test()\n    {\n        $someServiceMock->expects($this->exactly(3))\n            ->method('prepare')\n            ->withConsecutive(\n                [1],\n            );\n    }\n}",
            "<?php\nfinal class RepeatedSame extends TestCase\n{\n    public function test()\n    {\n        $someServiceMock->expects($this->exactly(3))\n            ->method('prepare')\n            ->with(\n                1,\n            );\n    }\n}",
        );
    }

    #[test]
    fn unwraps_equalto_items() {
        assert_rule(
            &SingleWithConsecutiveToWith::default(),
            "<?php\nfinal class WithAssertInside extends TestCase\n{\n    public function test()\n    {\n        $someServiceMock->expects($this->exactly(3))\n            ->method('prepare')\n            ->withConsecutive(\n                [\n                    $this->equalTo('first'),\n                    $this->equalTo('second')\n                ]\n            );\n    }\n}",
            "<?php\nfinal class WithAssertInside extends TestCase\n{\n    public function test()\n    {\n        $someServiceMock->expects($this->exactly(3))\n            ->method('prepare')->with('first', 'second');\n    }\n}",
        );
    }

    #[test]
    fn renames_a_single_willreturnonconsecutivecalls() {
        assert_rule(
            &SingleWithConsecutiveToWith::default(),
            "<?php\nfinal class WillReturnTheSame extends TestCase\n{\n    public function test()\n    {\n        $someServiceMock->method('prepare')\n            ->willReturnOnConsecutiveCalls(\n                [1],\n            );\n    }\n}",
            "<?php\nfinal class WillReturnTheSame extends TestCase\n{\n    public function test()\n    {\n        $someServiceMock->method('prepare')\n            ->willReturn(\n                [1],\n            );\n    }\n}",
        );
    }

    #[test]
    fn spreads_arguments_given_as_one_expression() {
        assert_rule(
            &SingleWithConsecutiveToWith::default(),
            "<?php\nfinal class VariableArguments extends TestCase\n{\n    public function test()\n    {\n        $someServiceMock->withConsecutive($arguments);\n        $someServiceMock->withConsecutive([1, ...$rest]);\n    }\n}",
            "<?php\nfinal class VariableArguments extends TestCase\n{\n    public function test()\n    {\n        $someServiceMock->with(...$arguments);\n        $someServiceMock->with(1, ...$rest);\n    }\n}",
        );
    }

    #[test]
    fn skips_multiple_values_a_spread_and_keys() {
        assert_rule(
            &SingleWithConsecutiveToWith::default(),
            "<?php\nfinal class SkipMultipleValues extends TestCase\n{\n    public function test()\n    {\n        $someServiceMock->withConsecutive([1], [2]);\n        $someServiceMock->withConsecutive(...$items);\n        $someServiceMock->withConsecutive(['key' => 1]);\n    }\n}",
            "<?php\nfinal class SkipMultipleValues extends TestCase\n{\n    public function test()\n    {\n        $someServiceMock->withConsecutive([1], [2]);\n        $someServiceMock->withConsecutive(...$items);\n        $someServiceMock->withConsecutive(['key' => 1]);\n    }\n}",
        );
    }
}
