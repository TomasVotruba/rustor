//! Wraps an array a method declaring a Collection return type returns in `new ArrayCollection()`, a port of
//! Rector's ReturnArrayToNewArrayCollectionRector.

use std::collections::HashSet;

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::{
    COLLECTION_CLASS, each_method, is_name, new_array_collection, node_address,
};
use rustor_base::rule::internal::flow::Atom;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};

/// Wraps the returned arrays.
#[derive(Default)]
pub struct ReturnArrayToNewArrayCollection;

impl Rule for ReturnArrayToNewArrayCollection {
    fn name(&self) -> &'static str {
        "doctrine-return-array-to-new-array-collection"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut wrapped = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let types = context.file_object_types(tree);
            each_method(tree, &mut |_, method| {
                let Some(body) = method.stmt.as_ref() else {
                    return;
                };
                if !is_name(method.return_type.as_ref(), COLLECTION_CLASS) {
                    return;
                }
                // Rector's traversal goes into closures too
                inspect(body, &mut |node| match node {
                    Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => false,
                    Node::StmtReturn(statement) => {
                        if statement
                            .expr
                            .as_ref()
                            .is_some_and(|expr| types.bound(expr).is_some_and(|known| known.is(&Atom::ARRAY)))
                        {
                            wrapped.insert(node_address(node));
                        }
                        true
                    }
                    _ => true,
                });
            });
        }
        if wrapped.is_empty() {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let address = node_address(node);
            if let Node::StmtReturn(statement) = node
                && wrapped.contains(&address)
                && let Some(expr) = statement.expr.take()
            {
                statement.expr = Some(new_array_collection(arena, expr));
                changed = true;
            }
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::ReturnArrayToNewArrayCollection;
    use rustor_base::testing::assert_rule;

    fn assert_applies(source: &str, expected: &str) {
        assert_rule(&ReturnArrayToNewArrayCollection, source, expected);
    }

    #[test]
    fn wraps_a_returned_array_literal() {
        assert_applies(
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    public function getItems(): Collection
    {
        return [];
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    public function getItems(): Collection
    {
        return new \Doctrine\Common\Collections\ArrayCollection([]);
    }
}"#,
        );
    }

    #[test]
    fn wraps_a_returned_array_variable() {
        assert_applies(
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    public function getItems(): Collection
    {
        $items = [1, 2, 3];
        $items[] = 4;
        return $items;
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    public function getItems(): Collection
    {
        $items = [1, 2, 3];
        $items[] = 4;
        return new \Doctrine\Common\Collections\ArrayCollection($items);
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_returned_unknown_alone() {
        let source = r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    public function getItems(): Collection
    {
        return $this->items;
    }
}"#;
        assert_applies(source, source);
    }

    #[test]
    fn leaves_a_method_without_a_collection_return_type_alone() {
        let source = r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    public function getItems(): array
    {
        return [];
    }
}"#;
        assert_applies(source, source);
    }

    #[test]
    fn wraps_the_return_of_a_closure_and_of_its_call() {
        assert_applies(
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    public function getItems(): Collection
    {
        $callback = function () {
            return [];
        };
        return $callback();
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    public function getItems(): Collection
    {
        $callback = function () {
            return new \Doctrine\Common\Collections\ArrayCollection([]);
        };
        return new \Doctrine\Common\Collections\ArrayCollection($callback());
    }
}"#,
        );
    }
}
