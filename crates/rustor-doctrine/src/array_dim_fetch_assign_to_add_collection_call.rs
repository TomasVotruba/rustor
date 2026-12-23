//! Appends to a Doctrine collection with add() rather than array syntax: `$this->items[] = $item;` becomes
//! `$this->items->add($item);` once `$this->items` is a proven Collection.

use std::sync::Arc;

use php_parser::ast::{Node, StmtExpression};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::{CollectionTypes, method_call};
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token, set_leading_trivia};
use rustor_base::rule::internal::scope::walk;

/// Replaces `$collection[] = $item` statements with add() calls.
#[derive(Default)]
pub struct ArrayDimFetchAssignToAddCollectionCall {
    class_registry: Option<Arc<Registry>>,
}

impl ArrayDimFetchAssignToAddCollectionCall {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        ArrayDimFetchAssignToAddCollectionCall {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for ArrayDimFetchAssignToAddCollectionCall {
    fn name(&self) -> &'static str {
        "doctrine-array-dim-fetch-assign-to-add-collection-call"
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
                if fetch.dim.is_none()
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
            let mut call = method_call(arena, receiver, "add", vec![value]);
            set_leading_trivia(arena, &mut call, leading);
            statement.expr = Some(call);
            true
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::ArrayDimFetchAssignToAddCollectionCall;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&ArrayDimFetchAssignToAddCollectionCall::new(), source, expected);
    }

    #[test]
    fn adds_to_a_property_documented_as_a_collection() {
        check(
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SetItems
{
    /**
     * @var Collection<int, string>
     */
    public $items;

    public function setItems($item)
    {
        $this->items[] = $item;
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SetItems
{
    /**
     * @var Collection<int, string>
     */
    public $items;

    public function setItems($item)
    {
        $this->items->add($item);
    }
}"#,
        );
    }

    #[test]
    fn adds_to_a_variable_a_typed_getter_returns() {
        check(
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class Getter
{
    public function run($item)
    {
        $items = $this->getItems();
        $items[] = $item;
    }

    private function getItems(): Collection
    {
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class Getter
{
    public function run($item)
    {
        $items = $this->getItems();
        $items->add($item);
    }

    private function getItems(): Collection
    {
    }
}"#,
        );
    }

    #[test]
    fn skips_a_keyed_write() {
        check(
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SkipDim
{
    /** @var Collection<int, string> */
    public $items;

    public function setItems($item)
    {
        $this->items[5] = $item;
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SkipDim
{
    /** @var Collection<int, string> */
    public $items;

    public function setItems($item)
    {
        $this->items[5] = $item;
    }
}"#,
        );
    }

    #[test]
    fn skips_an_array_property() {
        check(
            r#"<?php
final class SkipNonCollection
{
    /** @var array<int, string> */
    public $items;

    public function setItems($item)
    {
        $this->items[] = $item;
    }
}"#,
            r#"<?php
final class SkipNonCollection
{
    /** @var array<int, string> */
    public $items;

    public function setItems($item)
    {
        $this->items[] = $item;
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
        $_SERVER[] = 'secret';
        $_SERVER = $server;
    }
}"#;
        check(source, source);
    }
}
