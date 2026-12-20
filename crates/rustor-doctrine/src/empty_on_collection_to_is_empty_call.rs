//! Turns `empty($collection)` into `$collection->isEmpty()` - port of Rector's
//! EmptyOnCollectionToIsEmptyCallRector. As Rector reads the type PHPStan
//! infers, the value must be a Collection that is not nullable.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{ExprMethodCall, IntoNode, Node};
use php_parser::token::TokenId;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::CollectionTypes;
use rustor_base::rule::internal::nodeutil::identifier;
use rustor_base::rule::internal::nodewalk::{replace, set_leading_trivia};
use rustor_base::rule::internal::scope;
use rustor_base::rule::internal::tokens;

/// Turns empty() on a Collection into isEmpty().
#[derive(Default)]
pub struct EmptyOnCollectionToIsEmptyCall {
    class_registry: Option<Arc<Registry>>,
}

impl EmptyOnCollectionToIsEmptyCall {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves Collection subtypes against project-wide data.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        EmptyOnCollectionToIsEmptyCall {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for EmptyOnCollectionToIsEmptyCall {
    fn name(&self) -> &'static str {
        "doctrine-empty-on-collection-to-is-empty-call"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut matched = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let mut collection_types = None;
            scope::walk(tree, &mut |node, scope| {
                let Node::ExprEmpty(empty) = node else {
                    return;
                };
                let collection_types = collection_types
                    .get_or_insert_with(|| CollectionTypes::new(context, tree, self.class_registry.as_deref()));
                if empty
                    .expr
                    .as_ref()
                    .is_some_and(|expr| collection_types.non_null_collection(expr, scope))
                {
                    matched.insert(std::ptr::from_ref(&**empty) as usize);
                }
            });
        }
        if matched.is_empty() {
            return false;
        }
        let arena = context.arena;
        replace(root, &mut |node| {
            let Node::ExprEmpty(empty) = node else {
                return None;
            };
            if !matched.contains(&(std::ptr::from_ref(&**empty) as usize)) {
                return None;
            }
            let mut expr = empty.expr.take()?;
            set_leading_trivia(arena, &mut expr, empty.empty_tkn.and_then(|token| token.free_floating));
            Some(
                ExprMethodCall {
                    var: Some(expr),
                    object_operator_tkn: Some(tokens::token(arena, TokenId::T_OBJECT_OPERATOR, "->")),
                    method: Some(identifier(arena, TokenId::T_STRING, "isEmpty")),
                    open_parenthesis_tkn: Some(tokens::char_token(arena, b'(')),
                    close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
                    ..Default::default()
                }
                .node(arena),
            )
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&EmptyOnCollectionToIsEmptyCall::new(), source, expected);
    }

    #[test]
    fn turns_empty_on_an_initialized_collection_property_into_isempty() {
        check(
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @var Collection<int, string>
     */
    private Collection $items;

    public function __construct()
    {
        $this->items = new ArrayCollection();
    }

    public function isNone()
    {
        return empty($this->items);
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @var Collection<int, string>
     */
    private Collection $items;

    public function __construct()
    {
        $this->items = new ArrayCollection();
    }

    public function isNone()
    {
        return $this->items->isEmpty();
    }
}"#,
        );
    }

    #[test]
    fn reads_the_var_of_an_untyped_property() {
        check(
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @var Collection<int, string>
     */
    private $items;

    public function __construct()
    {
        $this->items = new ArrayCollection();
    }

    public function isNone()
    {
        return empty($this->items);
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @var Collection<int, string>
     */
    private $items;

    public function __construct()
    {
        $this->items = new ArrayCollection();
    }

    public function isNone()
    {
        return $this->items->isEmpty();
    }
}"#,
        );
    }

    #[test]
    fn reads_a_typed_parameter() {
        check(
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @var Collection<int, string>
     */
    private Collection $items;

    public function __construct()
    {
        $this->items = new ArrayCollection();
    }

    public function isNone(Collection $items)
    {
        return empty($items);
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @var Collection<int, string>
     */
    private Collection $items;

    public function __construct()
    {
        $this->items = new ArrayCollection();
    }

    public function isNone(Collection $items)
    {
        return $items->isEmpty();
    }
}"#,
        );
    }

    #[test]
    fn reads_a_local_assigned_the_property() {
        check(
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @var Collection<int, string>
     */
    private Collection $items;

    public function __construct()
    {
        $this->items = new ArrayCollection();
    }

    public function isNone()
    {
        $items = $this->items;
        return empty($items);
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @var Collection<int, string>
     */
    private Collection $items;

    public function __construct()
    {
        $this->items = new ArrayCollection();
    }

    public function isNone()
    {
        $items = $this->items;
        return $items->isEmpty();
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_nullable_parameter_alone() {
        check(
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @var Collection<int, string>
     */
    private Collection $items;

    public function __construct()
    {
        $this->items = new ArrayCollection();
    }

    public function isNone(?Collection $items)
    {
        return empty($items);
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @var Collection<int, string>
     */
    private Collection $items;

    public function __construct()
    {
        $this->items = new ArrayCollection();
    }

    public function isNone(?Collection $items)
    {
        return empty($items);
    }
}"#,
        );
    }

    #[test]
    fn leaves_an_array_alone() {
        check(
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @var array<int, string>
     */
    private array $items;

    public function __construct()
    {
        $this->items = new ArrayCollection();
    }

    public function isNone()
    {
        return empty($this->items);
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @var array<int, string>
     */
    private array $items;

    public function __construct()
    {
        $this->items = new ArrayCollection();
    }

    public function isNone()
    {
        return empty($this->items);
    }
}"#,
        );
    }
}
