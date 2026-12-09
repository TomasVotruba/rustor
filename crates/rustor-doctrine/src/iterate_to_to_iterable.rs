//! Moves Doctrine ORM 2.8 code off the deprecated `iterate()` - port of
//! Rector's IterateToToIterableRector. A query's `->iterate()` becomes
//! `->toIterable()`, a method returning `IterableResult` returns `iterable`,
//! and a foreach over an `IterableResult` reads each row's entity `$row[0]` as
//! `$row`.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{IntoNode, Name, Node, StmtForeach, Vec};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::{
    ABSTRACT_QUERY_CLASS, ITERABLE_RESULT_CLASS, is_instance, is_method, rename_method,
};
use rustor_base::rule::internal::nodeutil::{identifier_name, name_part, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, leading_token, replace};
use rustor_base::rule::internal::objecttype::{self, Resolver};

/// Replaces iterate() with toIterable().
#[derive(Default)]
pub struct IterateToToIterable {
    class_registry: Option<Arc<Registry>>,
}

impl IterateToToIterable {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        IterateToToIterable {
            class_registry: Some(class_registry),
        }
    }
}

fn address<T>(node: &T) -> usize {
    std::ptr::from_ref(node) as usize
}

impl Rule for IterateToToIterable {
    fn name(&self) -> &'static str {
        "doctrine-iterate-to-to-iterable"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut calls = HashSet::new();
        let mut methods = HashSet::new();
        let mut entity_reads = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| match node {
                Node::ExprMethodCall(call)
                    if is_method(call, &["iterate"])
                        && call
                            .var
                            .as_ref()
                            .is_some_and(|var| is_instance(&resolver, var, scope, ABSTRACT_QUERY_CLASS)) =>
                {
                    calls.insert(address(&**call));
                }
                Node::StmtClassMethod(method)
                    if method
                        .return_type
                        .as_ref()
                        .and_then(resolved_name)
                        .is_some_and(|name| name.eq_ignore_ascii_case(ITERABLE_RESULT_CLASS)) =>
                {
                    methods.insert(address(&**method));
                }
                Node::StmtForeach(foreach)
                    if foreach
                        .expr
                        .as_ref()
                        .is_some_and(|expr| is_instance(&resolver, expr, scope, ITERABLE_RESULT_CLASS)) =>
                {
                    entity_reads.extend(row_entity_reads(foreach));
                }
                _ => {}
            });
        }
        if calls.is_empty() && methods.is_empty() && entity_reads.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            match node {
                Node::ExprMethodCall(call) if calls.contains(&address(&**call)) => {
                    rename_method(arena, call, "toIterable");
                }
                Node::StmtClassMethod(method) if methods.contains(&address(&**method)) => {
                    let trivia = method
                        .return_type
                        .as_ref()
                        .and_then(leading_token)
                        .and_then(|token| token.free_floating);
                    let mut parts = Vec::new_in(arena);
                    parts.push(name_part(arena, "iterable", trivia));
                    method.return_type = Some(
                        Name {
                            parts: Some(parts),
                            ..Default::default()
                        }
                        .node(arena),
                    );
                }
                _ => {}
            }
            true
        });
        if entity_reads.is_empty() {
            return true;
        }
        replace(root, &mut |node| match node {
            Node::ExprArrayDimFetch(fetch) if entity_reads.contains(&address(&**fetch)) => fetch.var.take(),
            _ => None,
        });
        true
    }
}

/// The `$row[0]` reads of the foreach body. A row read any other way keeps the
/// loop unchanged, as its other keys hold no entity.
fn row_entity_reads(foreach: &StmtForeach<'_>) -> std::vec::Vec<usize> {
    let Some(Node::ExprVariable(variable)) = foreach.var.as_ref() else {
        return std::vec::Vec::new();
    };
    if foreach.ampersand_tkn.is_some() {
        return std::vec::Vec::new();
    }
    let Some(name) = identifier_name(variable.name.as_ref()) else {
        return std::vec::Vec::new();
    };
    let Some(body) = foreach.stmt.as_ref() else {
        return std::vec::Vec::new();
    };
    let mut reads = std::vec::Vec::new();
    let mut other_use = false;
    inspect(body, &mut |node| {
        if let Node::ExprArrayDimFetch(fetch) = node
            && fetch.var.as_ref().is_some_and(|var| is_variable(var, name))
            && matches!(fetch.dim.as_ref(), Some(Node::ScalarLnumber(number)) if text(number.value) == "0")
        {
            reads.push(address(&**fetch));
            return false;
        }
        if is_variable(node, name) {
            other_use = true;
        }
        true
    });
    if other_use {
        return std::vec::Vec::new();
    }
    reads
}

fn is_variable(node: &Node<'_>, name: &str) -> bool {
    matches!(node, Node::ExprVariable(variable) if identifier_name(variable.name.as_ref()) == Some(name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&IterateToToIterable::new(), source, expected);
    }

    #[test]
    fn renames_iterate_on_a_typed_query() {
        check(
            r#"<?php
class Replace
{
    public function getResults(\Doctrine\ORM\Query $query): iterable
    {
        return $query->iterate();
    }
}"#,
            r#"<?php
class Replace
{
    public function getResults(\Doctrine\ORM\Query $query): iterable
    {
        return $query->toIterable();
    }
}"#,
        );
    }

    #[test]
    fn reads_the_entity_of_a_foreach_row_directly() {
        check(
            r#"<?php
use Doctrine\ORM\Internal\Hydration\IterableResult;
class ReplaceWithForeach
{
    public function getResults(IterableResult $iterableResult)
    {
        foreach ($iterableResult as $result) {
            $entityIsHere = $result[0];
        }
    }
}"#,
            r#"<?php
use Doctrine\ORM\Internal\Hydration\IterableResult;
class ReplaceWithForeach
{
    public function getResults(IterableResult $iterableResult)
    {
        foreach ($iterableResult as $result) {
            $entityIsHere = $result;
        }
    }
}"#,
        );
    }

    #[test]
    fn replaces_an_iterableresult_return_type() {
        check(
            r#"<?php
use Doctrine\ORM\Internal\Hydration\IterableResult;
class Repository
{
    public function run(): IterableResult
    {
    }
}"#,
            r#"<?php
use Doctrine\ORM\Internal\Hydration\IterableResult;
class Repository
{
    public function run(): iterable
    {
    }
}"#,
        );
    }

    #[test]
    fn skips_a_mixed_query() {
        check(
            r#"<?php
class SkipIterateMixed
{
    public function getResults(mixed $query): iterable
    {
        return $query->iterate();
    }
}"#,
            r#"<?php
class SkipIterateMixed
{
    public function getResults(mixed $query): iterable
    {
        return $query->iterate();
    }
}"#,
        );
    }

    #[test]
    fn skips_a_row_read_by_another_key() {
        check(
            r#"<?php
use Doctrine\ORM\Internal\Hydration\IterableResult;
class Skip
{
    public function run(IterableResult $iterableResult)
    {
        foreach ($iterableResult as $row) {
            $entity = $row[0];
            $count = $row['total'];
        }
    }
}"#,
            r#"<?php
use Doctrine\ORM\Internal\Hydration\IterableResult;
class Skip
{
    public function run(IterableResult $iterableResult)
    {
        foreach ($iterableResult as $row) {
            $entity = $row[0];
            $count = $row['total'];
        }
    }
}"#,
        );
    }
}
