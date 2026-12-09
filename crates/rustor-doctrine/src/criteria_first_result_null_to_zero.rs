//! Passes a Criteria first result of 0 instead of the null doctrine/collections
//! 1.7 deprecated.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Argument, Node};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::{CRITERIA_CLASS, arguments, is_criteria, is_instance, is_method};
use rustor_base::rule::internal::funccall::is_constant;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::snippet;

/// Turns `$criteria->setFirstResult(null)` and the null third argument of
/// `new Criteria(...)` (or a `firstResult: null` named one) into 0.
#[derive(Default)]
pub struct CriteriaFirstResultNullToZero {
    class_registry: Option<Arc<Registry>>,
}

impl CriteriaFirstResultNullToZero {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        CriteriaFirstResultNullToZero {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for CriteriaFirstResultNullToZero {
    fn name(&self) -> &'static str {
        "doctrine-criteria-first-result-null-to-zero"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut replaced = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let (argument_nodes, position) = match node {
                    Node::ExprMethodCall(call) => {
                        if !is_method(call, &["setFirstResult"])
                            || !call.var.as_ref().is_some_and(|var| is_criteria(&resolver, var, scope))
                        {
                            return;
                        }
                        (call.args.as_deref(), 0)
                    }
                    Node::ExprNew(new) => {
                        if !is_instance(&resolver, node, scope, CRITERIA_CLASS) {
                            return;
                        }
                        (new.args.as_deref(), 2)
                    }
                    _ => return,
                };
                let Some(arguments) = arguments(argument_nodes) else {
                    return;
                };
                if let Some(first_result) = first_result_argument(&arguments, position)
                    && first_result.expr.as_ref().is_some_and(|expr| is_constant(expr, "null"))
                {
                    replaced.insert(std::ptr::from_ref(first_result) as usize);
                }
            });
        }
        if replaced.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            if let Node::Argument(argument) = node
                && replaced.contains(&(std::ptr::from_ref(&**argument) as usize))
                && let Some(old) = argument.expr.as_ref()
                && let Some(zero) = snippet::parse_expression(arena, "0")
            {
                argument.expr = Some(snippet::replacement(arena, zero, old));
            }
            true
        });
        true
    }
}

/// The argument named firstResult, or else the positional one at position.
fn first_result_argument<'t, 'a>(arguments: &[&'t Argument<'a>], position: usize) -> Option<&'t Argument<'a>> {
    if let Some(named) = arguments
        .iter()
        .find(|argument| identifier_name(argument.name.as_ref()) == Some("firstResult"))
    {
        return Some(named);
    }
    arguments
        .get(position)
        .copied()
        .filter(|argument| argument.name.is_none())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{assert_rule, with_root};

    fn check(source: &str, expected: &str) {
        let mut registry = Registry::new();
        with_root(source, |_, root| registry.collect(root));
        assert_rule(
            &CriteriaFirstResultNullToZero::with_registry(Arc::new(registry)),
            source,
            expected,
        );
    }

    #[test]
    fn replaces_a_null_first_result() {
        check(
            r#"<?php
use Doctrine\Common\Collections\Criteria;

function run(Criteria $criteria): array
{
    $criteria->setFirstResult(null)->setMaxResults(10);
    Criteria::create()->setFirstResult(NULL);
    return [new Criteria(null, null, null, 10), new Criteria(firstResult: null)];
}"#,
            r#"<?php
use Doctrine\Common\Collections\Criteria;

function run(Criteria $criteria): array
{
    $criteria->setFirstResult(0)->setMaxResults(10);
    Criteria::create()->setFirstResult(0);
    return [new Criteria(null, null, 0, 10), new Criteria(firstResult: 0)];
}"#,
        );
    }

    #[test]
    fn skips_a_non_null_value_and_another_object() {
        check(
            r#"<?php
use Doctrine\Common\Collections\Criteria;

function run(Criteria $criteria, ?int $offset, $paginator): void
{
    $criteria->setFirstResult($offset);
    $paginator->setFirstResult(null);
    new Criteria(null, null, $offset, null);
    new Criteria(maxResults: null);
}"#,
            r#"<?php
use Doctrine\Common\Collections\Criteria;

function run(Criteria $criteria, ?int $offset, $paginator): void
{
    $criteria->setFirstResult($offset);
    $paginator->setFirstResult(null);
    new Criteria(null, null, $offset, null);
    new Criteria(maxResults: null);
}"#,
        );
    }
}
