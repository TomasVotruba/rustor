//! Replaces the aggregation Builder::execute() doctrine/mongodb-odm 2.2 deprecated with
//! getAggregation()->getIterator().

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{ExprMethodCall, ExprVariable, IntoNode, Node};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::{arguments, is_instance, is_method, new_method_call, rename_method};
use rustor_base::rule::internal::nodewalk::replace;
use rustor_base::rule::internal::objecttype::{Resolver, walk};

const AGGREGATION_BUILDER_CLASS: &str = "Doctrine\\ODM\\MongoDB\\Aggregation\\Builder";

/// Turns `$builder->execute($options)` into `$builder->getAggregation($options)->getIterator()` when the receiver
/// is proven an aggregation Builder.
#[derive(Default)]
pub struct AggregationBuilderExecuteToGetAggregation {
    class_registry: Option<Arc<Registry>>,
}

impl AggregationBuilderExecuteToGetAggregation {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        AggregationBuilderExecuteToGetAggregation {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for AggregationBuilderExecuteToGetAggregation {
    fn name(&self) -> &'static str {
        "doctrine-aggregation-builder-execute-to-get-aggregation"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut execute_calls = HashSet::new();
        {
            let resolver = Resolver::with_class_registry(root, self.class_registry.as_deref());
            walk(root, &mut |node, scope| {
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                // a first-class callable `execute(...)` has no plain argument list
                if !is_method(call, &["execute"]) || arguments(call.args.as_deref()).is_none() {
                    return;
                }
                if call
                    .var
                    .as_ref()
                    .is_some_and(|receiver| is_instance(&resolver, receiver, scope, AGGREGATION_BUILDER_CLASS))
                {
                    execute_calls.insert(&**call as *const ExprMethodCall<'_> as usize);
                }
            });
        }
        if execute_calls.is_empty() {
            return false;
        }
        let arena = context.arena;
        replace(root, &mut |node| {
            let Node::ExprMethodCall(call) = node else {
                return None;
            };
            if !execute_calls.remove(&(&**call as *const ExprMethodCall<'_> as usize)) {
                return None;
            }
            rename_method(arena, call, "getAggregation");
            let call = std::mem::replace(node, ExprVariable::default().node(arena));
            Some(new_method_call(arena, call, "getIterator", None, None))
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::AggregationBuilderExecuteToGetAggregation;
    use rustor_base::classresolver::Registry;
    use rustor_base::testing::{assert_rule, with_root};

    fn check(source: &str, expected: &str) {
        let mut registry = Registry::new();
        with_root(source, |_, root| registry.collect(root));
        assert_rule(
            &AggregationBuilderExecuteToGetAggregation::with_registry(Arc::new(registry)),
            source,
            expected,
        );
    }

    #[test]
    fn replaces_execute_on_an_aggregation_builder() {
        check(
            r#"<?php
use Doctrine\ODM\MongoDB\Aggregation\Builder;

function run(Builder $builder)
{
    $builder->execute();
    return $builder->execute(['allowDiskUse' => true]);
}"#,
            r#"<?php
use Doctrine\ODM\MongoDB\Aggregation\Builder;

function run(Builder $builder)
{
    $builder->getAggregation()->getIterator();
    return $builder->getAggregation(['allowDiskUse' => true])->getIterator();
}"#,
        );
    }

    #[test]
    fn skips_another_receiver_and_a_first_class_callable() {
        check(
            r#"<?php
use Doctrine\ODM\MongoDB\Aggregation\Builder;

function run(\PDOStatement $statement, Builder $builder, $unknown)
{
    $statement->execute([]);
    $unknown->execute();
    return $builder->execute(...);
}"#,
            r#"<?php
use Doctrine\ODM\MongoDB\Aggregation\Builder;

function run(\PDOStatement $statement, Builder $builder, $unknown)
{
    $statement->execute([]);
    $unknown->execute();
    return $builder->execute(...);
}"#,
        );
    }
}
