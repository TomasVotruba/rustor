//! Turns the loose toEqual() into the strict toBe() when the value is known to
//! have the type of the expected scalar - port of Rector's ToEqualToToBeRector.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{ExprMethodCall, Node};

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::boolexpr::{is_false, is_true};
use rustor_base::rule::internal::callarg::{positional_arguments, string_value};
use rustor_base::rule::internal::flow::{Kind, TypeMap};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::pest::{expected_value, is_rooted_in_expect, method_call_named, rename_method};

/// Turns `expect((float) $price)->toEqual(12.5)` into `expect((float) $price)->toBe(12.5)`.
#[derive(Default)]
pub struct PestToEqualToToBe {
    signatures: Option<Arc<Collector>>,
}

impl PestToEqualToToBe {
    pub fn new() -> Self {
        Self::default()
    }

    /// Also types the calls by the return type the collected classes and functions declare.
    pub fn with_signatures(signatures: Arc<Collector>) -> Self {
        PestToEqualToToBe {
            signatures: Some(signatures),
        }
    }
}

impl Rule for PestToEqualToToBe {
    fn name(&self) -> &'static str {
        "pest-to-equal-to-to-be"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut matched = HashSet::new();
        inspect(root, &mut |node| {
            if let Some(call) = method_call_named(node, &["toEqual"])
                && is_rooted_in_expect(node)
            {
                matched.insert(address(call));
            }
            true
        });
        if matched.is_empty() {
            return false;
        }
        let flow = context.types(root, self.signatures.as_deref());
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::ExprMethodCall(call) = node
                && matched.contains(&address(call))
                && is_same_scalar_type(call, &flow)
            {
                rename_method(context.arena, call, "toBe");
                changed = true;
            }
            true
        });
        changed
    }
}

fn address(call: &ExprMethodCall<'_>) -> usize {
    std::ptr::from_ref(call) as usize
}

/// Whether the value has the type of the scalar literal toEqual() is called with, so == and === agree on them.
fn is_same_scalar_type(call: &ExprMethodCall<'_>, flow: &TypeMap) -> bool {
    let expected = call
        .args
        .as_deref()
        .and_then(positional_arguments)
        .and_then(|arguments| arguments.first()?.expr.as_ref());
    let (Some(expected), Some(actual)) = (expected, expected_value(call)) else {
        return false;
    };
    let expected_kind = match expected {
        Node::ScalarLnumber(_) => Kind::Int,
        Node::ScalarDnumber(_) => Kind::Float,
        Node::ScalarString(_) if !may_be_numeric(expected) => Kind::String,
        _ if is_true(expected) || is_false(expected) => Kind::Bool,
        _ => return false,
    };
    flow.kind(actual) == expected_kind
}

/// Whether a string may be numeric: those are compared as numbers, "1.0" equals "1".
fn may_be_numeric(expr: &Node<'_>) -> bool {
    string_value(expr).is_none_or(|value| {
        value
            .trim_ascii_start()
            .first()
            .is_some_and(|byte| byte.is_ascii_digit() || matches!(byte, b'+' | b'-' | b'.'))
    })
}

#[cfg(test)]
mod tests {
    use super::PestToEqualToToBe;
    use rustor_base::testing::assert_rule;

    #[test]
    fn compares_a_value_of_the_same_type_strictly() {
        assert_rule(
            &PestToEqualToToBe::new(),
            "<?php
expect((float) $price)->toEqual(12.5);
expect((int) $count)->toEqual(2, 'some message');
expect((string) $name)->not->toEqual('Tom');
expect((bool) $active)->toEqual(true);
expect(count($items))->toEqual(3)
    ->and((float) $total)->toEqual(0.0);",
            "<?php
expect((float) $price)->toBe(12.5);
expect((int) $count)->toBe(2, 'some message');
expect((string) $name)->not->toBe('Tom');
expect((bool) $active)->toBe(true);
expect(count($items))->toBe(3)
    ->and((float) $total)->toBe(0.0);",
        );
    }

    #[test]
    fn leaves_an_unknown_or_other_type_untouched() {
        let source = "<?php
$name = rand(0, 1) ? 'Tom' : null;
expect($name)->toEqual('');
expect($price)->toEqual(12.5);
expect($json['total'])->toEqual(10);
expect((float) $price)->toEqual($expected);
expect((float) $price)->toEqual(12);
expect((int) $count)->toEqual('two');
expect((array) $items)->toEqual(['a' => 1]);
expect((string) $price)->toEqual('12.50');";
        assert_rule(&PestToEqualToToBe::new(), source, source);
    }

    #[test]
    fn leaves_a_value_changed_along_the_chain_untouched() {
        let source = "<?php\nexpect((string) $json)->json()->toEqual('Tom');";
        assert_rule(&PestToEqualToToBe::new(), source, source);
    }
}
