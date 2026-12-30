//! Uses throwsUnless() instead of throwsIf() on a negated bool - port of
//! Rector's ThrowsIfNotToThrowsUnlessRector.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{ExprMethodCall, Node};

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::flow::{Kind, TypeMap};
use rustor_base::rule::internal::nodeutil::move_leading_trivia;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::pest::{is_rooted_in_test_call, method_call_named, rename_method};

/// Turns `it(...)->throwsIf(! $isSupported, ...)` into `it(...)->throwsUnless($isSupported, ...)`.
#[derive(Default)]
pub struct PestThrowsIfNotToThrowsUnless {
    signatures: Option<Arc<Collector>>,
}

impl PestThrowsIfNotToThrowsUnless {
    pub fn new() -> Self {
        Self::default()
    }

    /// Also types the calls by the return type the collected classes and functions declare.
    pub fn with_signatures(signatures: Arc<Collector>) -> Self {
        PestThrowsIfNotToThrowsUnless {
            signatures: Some(signatures),
        }
    }
}

impl Rule for PestThrowsIfNotToThrowsUnless {
    fn name(&self) -> &'static str {
        "pest-throws-if-not-to-throws-unless"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut has_throws_if = false;
        inspect(root, &mut |node| {
            has_throws_if |= method_call_named(node, &["throwsIf"]).is_some();
            !has_throws_if
        });
        if !has_throws_if {
            return false;
        }
        let flow = context.types(root, self.signatures.as_deref());
        let mut matched = HashSet::new();
        inspect(root, &mut |node| {
            if let Some(call) = method_call_named(node, &["throwsIf"])
                && is_negated_bool(call, &flow)
            {
                matched.insert(std::ptr::from_ref(call) as usize);
            }
            true
        });
        inspect_mut(root, &mut |node| {
            if let Node::ExprMethodCall(call) = node
                && matched.contains(&(std::ptr::from_ref(&**call) as usize))
                && let Some(Node::Argument(condition)) = call.args.as_mut().and_then(|arguments| arguments.first_mut())
                && let Some(Node::ExprBooleanNot(not)) = condition.expr.as_mut()
                && let Some(mut value) = not.expr.take()
            {
                if let Some(not) = &condition.expr {
                    move_leading_trivia(context.arena, not, &mut value);
                }
                condition.expr = Some(value);
                rename_method(context.arena, call, "throwsUnless");
            }
            true
        });
        !matched.is_empty()
    }
}

/// throwsUnless() calls a callable condition, so only a bool keeps its meaning.
fn is_negated_bool(call: &ExprMethodCall<'_>, flow: &TypeMap) -> bool {
    let Some(Node::Argument(condition)) = call.args.as_deref().and_then(<[Node<'_>]>::first) else {
        return false;
    };
    condition.name.is_none()
        && condition.variadic_tkn.is_none()
        && matches!(&condition.expr, Some(Node::ExprBooleanNot(not))
            if not.expr.as_ref().is_some_and(|value| flow.kind(value) == Kind::Bool))
        && call.var.as_ref().is_some_and(is_rooted_in_test_call)
}

#[cfg(test)]
mod tests {
    use super::PestThrowsIfNotToThrowsUnless;
    use rustor_base::testing::assert_rule;

    #[test]
    fn throws_unless_the_bool() {
        assert_rule(
            &PestThrowsIfNotToThrowsUnless::new(),
            "<?php
$isSupported = getenv('SUPPORTED') === '1';
it('throws', function () {
})->throwsIf(! $isSupported, RuntimeException::class, 'Not supported');",
            "<?php
$isSupported = getenv('SUPPORTED') === '1';
it('throws', function () {
})->throwsUnless($isSupported, RuntimeException::class, 'Not supported');",
        );
    }

    #[test]
    fn leaves_other_conditions_untouched() {
        let source = "<?php
$count = random_int(0, 2);
$isSupported = getenv('SUPPORTED') === '1';
it('throws')->throwsIf(! $count, RuntimeException::class);
it('throws')->throwsIf($isSupported, RuntimeException::class);
$builder->throwsIf(! $isSupported, RuntimeException::class);";
        assert_rule(&PestThrowsIfNotToThrowsUnless::new(), source, source);
    }
}
