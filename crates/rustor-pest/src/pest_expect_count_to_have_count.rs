//! Expects the items to have a count instead of comparing count() - port of
//! Rector's ExpectCountToHaveCountRector.

use std::sync::Arc;

use php_parser::ast::{Arena, ExprMethodCall, Node};

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::positional_arguments;
use rustor_base::rule::internal::flow::{Atom, TypeMap};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::pest::{
    expected_value, expected_value_mut, function_arguments, method_call_named, rename_method, replace_value,
    rewrite_last_matchers, take_function_arguments,
};

/// Turns `expect(count($items))->toBe(2)` into `expect($items)->toHaveCount(2)`.
#[derive(Default)]
pub struct PestExpectCountToHaveCount {
    signatures: Option<Arc<Collector>>,
    registry: Option<Arc<Registry>>,
}

impl PestExpectCountToHaveCount {
    pub fn new() -> Self {
        Self::default()
    }

    /// Also knows the Countable objects of the collected classes.
    pub fn with_project(signatures: Arc<Collector>, registry: Arc<Registry>) -> Self {
        PestExpectCountToHaveCount {
            signatures: Some(signatures),
            registry: Some(registry),
        }
    }
}

impl Rule for PestExpectCountToHaveCount {
    fn name(&self) -> &'static str {
        "pest-expect-count-to-have-count"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let flow = context.types(root, self.signatures.as_deref());
        let empty = Registry::new();
        let registry = self.registry.as_deref().unwrap_or(&empty);
        rewrite_last_matchers(root, &mut |call| {
            rewrite_to_be(context.arena, call, &flow, registry).is_some()
        })
    }
}

fn rewrite_to_be<'a>(
    arena: &'a Arena,
    call: &mut ExprMethodCall<'a>,
    flow: &TypeMap,
    registry: &Registry,
) -> Option<()> {
    if !identifier_name(call.method.as_ref())?.eq_ignore_ascii_case("toBe")
        || positional_arguments(call.args.as_deref()?)?.is_empty()
    {
        return None;
    }
    let count = expected_value(call)?;
    if !is_plain_count(count) && !is_countable_count(count, flow, registry) {
        return None;
    }
    let count = expected_value_mut(call)?;
    let items = match count {
        Node::ExprMethodCall(call) => call.var.take()?,
        _ => take_function_arguments(count).pop()?,
    };
    replace_value(arena, count, items);
    rename_method(arena, call, "toHaveCount");
    Some(())
}

/// Whether the node is count() with one argument, as with a mode it counts nested items too.
fn is_plain_count(node: &Node<'_>) -> bool {
    function_arguments(node, &["count", "sizeof"]).is_some_and(|arguments| arguments.len() == 1)
}

/// Whether the node is `->count()` of a Countable object, which toHaveCount() counts with that method.
fn is_countable_count(node: &Node<'_>, flow: &TypeMap, registry: &Registry) -> bool {
    method_call_named(node, &["count"]).is_some_and(|call| {
        call.args.as_ref().is_none_or(|arguments| arguments.is_empty())
            && call
                .var
                .as_ref()
                .and_then(|object| flow.documented(object))
                .is_some_and(|known| {
                    !known.is_never()
                        && known.atoms().iter().all(|atom| match atom {
                            Atom::Class(name) => registry.is_subtype_of(name, "Countable"),
                            Atom::Intersection(names) => {
                                names.iter().any(|name| registry.is_subtype_of(name, "Countable"))
                            }
                            _ => false,
                        })
                })
    })
}

#[cfg(test)]
mod tests {
    use super::PestExpectCountToHaveCount;
    use rustor_base::testing::{assert_rule, collector, registry};
    use std::sync::Arc;

    #[test]
    fn expects_the_items_to_have_a_count() {
        assert_rule(
            &PestExpectCountToHaveCount::new(),
            "<?php
expect(count($items))->toBe(2);
expect(count($this->getItems()))->toBe($expectedCount, 'some message');
expect(count($items))->not->toBe(0);",
            "<?php
expect($items)->toHaveCount(2);
expect($this->getItems())->toHaveCount($expectedCount, 'some message');
expect($items)->not->toHaveCount(0);",
        );
    }

    #[test]
    fn rewrites_each_value_of_a_chain() {
        assert_rule(
            &PestExpectCountToHaveCount::new(),
            "<?php
expect(count($items))->toBe(2)
    ->and($name)->toBe('Tom')
    ->and(count($names))->toBe(1);",
            "<?php
expect($items)->toHaveCount(2)
    ->and($name)->toBe('Tom')
    ->and($names)->toHaveCount(1);",
        );
    }

    #[test]
    fn rewrites_an_arrow_function() {
        assert_rule(
            &PestExpectCountToHaveCount::new(),
            "<?php\nit('works', fn () => expect(count($items))->toBe(2));",
            "<?php\nit('works', fn () => expect($items)->toHaveCount(2));",
        );
    }

    #[test]
    fn leaves_a_number_another_matcher_reads_untouched() {
        let source = "<?php
expect(count($items))->toBe(2)->toBeInt();
expect(count($items))->toBeInt()->toBe(2);";
        assert_rule(&PestExpectCountToHaveCount::new(), source, source);
    }

    #[test]
    fn leaves_other_counts_and_matchers_untouched() {
        let source = "<?php
expect(count($items, COUNT_RECURSIVE))->toBe(2);
expect(count($items))->toBeGreaterThan(2);
expect($items->count())->toBe(2);
$matcher->and(count($items))->toBe(2);";
        assert_rule(&PestExpectCountToHaveCount::new(), source, source);
    }

    #[test]
    fn counts_with_sizeof_or_a_countable_object() {
        assert_rule(
            &PestExpectCountToHaveCount::new(),
            "<?php
it('counts', function (array $items, ArrayObject $collection) {
    expect(sizeof($items))->toBe(2);
    expect($collection->count())->toBe(3);
});",
            "<?php
it('counts', function (array $items, ArrayObject $collection) {
    expect($items)->toHaveCount(2);
    expect($collection)->toHaveCount(3);
});",
        );
    }

    #[test]
    fn leaves_a_count_of_another_object_untouched() {
        let source = "<?php
/** @mixin ArrayObject */
class User
{
    public static function __callStatic($name, $arguments)
    {
    }
}
it('keeps count()', function (stdClass $query, $unknown) {
    expect($query->count())->toBe(2);
    expect($unknown->count())->toBe(2);
    expect($unknown->count(true))->toBe(2);
    expect(User::getIterator()->count())->toBe(2);
});";
        let signatures = Arc::new(collector(&[source]));
        let rule = PestExpectCountToHaveCount::with_project(signatures, Arc::new(registry(&[source])));
        assert_rule(&rule, source, source);
    }
}
