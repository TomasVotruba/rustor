//! Writes a Doctrine collection key with set() rather than array syntax: `$items[5] = 10;` becomes
//! `$items->set(5, 10);` once `$items` is a proven Collection.

use std::sync::Arc;

use php_parser::ast::{Node, StmtExpression};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::{CollectionTypes, method_call};
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token, set_leading_trivia};
use rustor_base::rule::internal::scope::walk;

/// Replaces `$collection[$key] = $value` statements with set() calls.
#[derive(Default)]
pub struct ArrayOffsetSetToSetCollectionCall {
    class_registry: Option<Arc<Registry>>,
}

impl ArrayOffsetSetToSetCollectionCall {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        ArrayOffsetSetToSetCollectionCall {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for ArrayOffsetSetToSetCollectionCall {
    fn name(&self) -> &'static str {
        "doctrine-array-offset-set-to-set-collection-call"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut statements = Vec::new();
        {
            let detector = CollectionTypes::new(context, root, self.class_registry.as_deref());
            walk(root, &mut |node, scope| {
                let Node::StmtExpression(statement) = node else {
                    return;
                };
                let Some(Node::ExprAssign(assign)) = statement.expr.as_ref() else {
                    return;
                };
                let Some(Node::ExprArrayDimFetch(fetch)) = assign.var.as_ref() else {
                    return;
                };
                if fetch.dim.is_some()
                    && fetch
                        .var
                        .as_ref()
                        .is_some_and(|receiver| detector.is_collection_or_null(receiver, scope))
                {
                    statements.push(&**statement as *const StmtExpression<'_> as usize);
                }
            });
        }
        if statements.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            let Node::StmtExpression(statement) = node else {
                return true;
            };
            if !statements.contains(&(&**statement as *const StmtExpression<'_> as usize)) {
                return true;
            }
            let Some(Node::ExprAssign(assign)) = statement.expr.as_mut() else {
                return true;
            };
            let (Some(Node::ExprArrayDimFetch(fetch)), Some(value)) = (assign.var.as_mut(), assign.expr.take()) else {
                return true;
            };
            let Some(receiver) = fetch.var.take() else {
                return true;
            };
            let leading = leading_token(&receiver).and_then(|token| token.free_floating);
            let Some(key) = fetch.dim.take() else {
                return true;
            };
            let mut call = method_call(arena, receiver, "set", vec![key, value]);
            set_leading_trivia(arena, &mut call, leading);
            statement.expr = Some(call);
            true
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::ArrayOffsetSetToSetCollectionCall;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&ArrayOffsetSetToSetCollectionCall::new(), source, expected);
    }

    #[test]
    fn sets_a_key_on_a_collection_a_typed_getter_returns() {
        check(
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    public function setItems()
    {
        $items = $this->getItems();
        $items[5] = 10;
    }

    private function getItems(): Collection
    {
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    public function setItems()
    {
        $items = $this->getItems();
        $items->set(5, 10);
    }

    private function getItems(): Collection
    {
    }
}"#,
        );
    }

    #[test]
    fn sets_a_key_on_a_collection_also_read_as_an_array_value() {
        check(
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    public function setItems()
    {
        $items = $this->getItems();
        $items[5] = 10;
        return ['items' => $items];
    }

    private function getItems(): Collection
    {
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    public function setItems()
    {
        $items = $this->getItems();
        $items->set(5, 10);
        return ['items' => $items];
    }

    private function getItems(): Collection
    {
    }
}"#,
        );
    }

    #[test]
    fn skips_a_collection_also_destructured() {
        let source = r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    public function setItems()
    {
        $items = $this->getItems();
        [$items] = [[]];
        $items[5] = 10;
    }

    private function getItems(): Collection
    {
    }
}"#;
        check(source, source);
    }

    #[test]
    fn sets_a_key_on_a_property_documented_as_a_collection() {
        check(
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /** @var Collection<string, int>|null */
    private $items;

    public function run()
    {
        $this->items['key'] = 1;
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /** @var Collection<string, int>|null */
    private $items;

    public function run()
    {
        $this->items->set('key', 1);
    }
}"#,
        );
    }

    #[test]
    fn skips_an_append() {
        check(
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SkipWithoutDim
{
    public function setItems(Collection $items)
    {
        $items[] = 10;
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SkipWithoutDim
{
    public function setItems(Collection $items)
    {
        $items[] = 10;
    }
}"#,
        );
    }

    #[test]
    fn skips_an_untyped_getter() {
        check(
            r#"<?php
final class SkipNonCollection
{
    public function setItems()
    {
        $items = $this->getItems();
        $items[5] = 10;
    }

    private function getItems()
    {
    }
}"#,
            r#"<?php
final class SkipNonCollection
{
    public function setItems()
    {
        $items = $this->getItems();
        $items[5] = 10;
    }

    private function getItems()
    {
    }
}"#,
        );
    }

    #[test]
    fn skips_variables_assigned_from_each_other() {
        let source = r#"<?php
final class SomeTest
{
    public function test()
    {
        $server = $_SERVER;
        $_SERVER['HTTP_AUTHORIZATION'] = 'secret';
        $_SERVER = $server;
    }
}"#;
        check(source, source);
    }
}
