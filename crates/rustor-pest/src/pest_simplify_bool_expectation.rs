//! Expects a truthy value instead of a bool cast, and drops the negation of a
//! bool - port of Rector's SimplifyBoolExpectationRector.

use std::sync::Arc;

use php_parser::ast::{Arena, ExprMethodCall, Node};

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::is_first_class_callable;
use rustor_base::rule::internal::flow::{Kind, TypeMap};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::pest::{
    boolean_matcher, expected_value, expected_value_mut, is_not, rename_method, replace_value, rewrite_last_matchers,
};

/// Turns `expect((bool) $items)->toBeTrue()` into `expect($items)->toBeTruthy()` and
/// `expect(! $isActive)->toBeTrue()` into `expect($isActive)->toBeFalse()`.
#[derive(Default)]
pub struct PestSimplifyBoolExpectation {
    signatures: Option<Arc<Collector>>,
}

impl PestSimplifyBoolExpectation {
    pub fn new() -> Self {
        Self::default()
    }

    /// Also types the calls by the return type the collected classes and functions declare.
    pub fn with_signatures(signatures: Arc<Collector>) -> Self {
        PestSimplifyBoolExpectation {
            signatures: Some(signatures),
        }
    }
}

impl Rule for PestSimplifyBoolExpectation {
    fn name(&self) -> &'static str {
        "pest-simplify-bool-expectation"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let flow = context.types(root, self.signatures.as_deref());
        rewrite_last_matchers(root, &mut |call| {
            let has_dropped_not = drop_not(context.arena, call, &flow).is_some();
            rewrite_value(context.arena, call, &flow).is_some() || has_dropped_not
        })
    }
}

fn rewrite_value<'a>(arena: &'a Arena, call: &mut ExprMethodCall<'a>, flow: &TypeMap) -> Option<()> {
    let is_true = boolean_matcher(call)?;
    let matcher = match expected_value(call)? {
        Node::ExprCastBool(_) if is_true => "toBeTruthy",
        Node::ExprCastBool(_) => "toBeFalsy",
        // ! turns any value to a bool, toBeTrue() and toBeFalse() check for a bool
        Node::ExprBooleanNot(not) if flow.kind(not.expr.as_ref()?) == Kind::Bool => opposite(is_true),
        _ => return None,
    };
    let slot = expected_value_mut(call)?;
    let value = match slot {
        Node::ExprCastBool(cast) => cast.expr.take()?,
        Node::ExprBooleanNot(not) => not.expr.take()?,
        _ => return None,
    };
    replace_value(arena, slot, value);
    rename_method(arena, call, matcher);
    Some(())
}

/// Turns `->not->toBeFalse()` into `->toBeTrue()` on a bool, other values are neither.
fn drop_not<'a>(arena: &'a Arena, call: &mut ExprMethodCall<'a>, flow: &TypeMap) -> Option<()> {
    let name = identifier_name(call.method.as_ref())?;
    let is_true = name.eq_ignore_ascii_case("toBeTrue");
    if !is_true && !name.eq_ignore_ascii_case("toBeFalse")
        || is_first_class_callable(call.args.as_deref().unwrap_or_default())
        || !is_not(call.var.as_ref()?)
        || flow.kind(expected_value(call)?) != Kind::Bool
    {
        return None;
    }
    let Node::ExprPropertyFetch(not) = call.var.as_mut()? else {
        return None;
    };
    let (value, operator) = (not.var.take()?, not.object_operator_tkn);
    call.var = Some(value);
    call.object_operator_tkn = operator;
    rename_method(arena, call, opposite(is_true));
    Some(())
}

fn opposite(is_true: bool) -> &'static str {
    if is_true { "toBeFalse" } else { "toBeTrue" }
}

#[cfg(test)]
mod tests {
    use super::PestSimplifyBoolExpectation;
    use rustor_base::testing::assert_rule;

    #[test]
    fn expects_the_value_itself() {
        assert_rule(
            &PestSimplifyBoolExpectation::new(),
            "<?php
it('checks bools', function (array $items, bool $isActive, string $name) {
    expect((bool) $items)->toBeTrue();
    expect((bool) $name)->toBeFalse('no name');
    expect(! $isActive)->toBeTrue();
    expect(! $isActive)->toBeFalse();
    expect($isActive)->not->toBeFalse();
    expect($isActive)->not->toBeTrue('inactive');
    expect($name)->toBeString()->and($isActive)->not->toBeFalse();
    expect((bool) $items)->not->toBeTrue();
    expect($isActive)
        ->not->toBeFalse();
});",
            "<?php
it('checks bools', function (array $items, bool $isActive, string $name) {
    expect($items)->toBeTruthy();
    expect($name)->toBeFalsy('no name');
    expect($isActive)->toBeFalse();
    expect($isActive)->toBeTrue();
    expect($isActive)->toBeTrue();
    expect($isActive)->toBeFalse('inactive');
    expect($name)->toBeString()->and($isActive)->toBeTrue();
    expect($items)->toBeFalsy();
    expect($isActive)
        ->toBeTrue();
});",
        );
    }

    #[test]
    fn leaves_negations_of_other_values_untouched() {
        let source = "<?php
it('keeps negations', function (array $items, ?bool $isActive) {
    expect(! $items)->toBeTrue();
    expect(! $isActive)->toBeTrue();
    expect($isActive)->not->toBeFalse();
    expect($items)->not->toBeTrue();
});";
        assert_rule(&PestSimplifyBoolExpectation::new(), source, source);
    }
}
