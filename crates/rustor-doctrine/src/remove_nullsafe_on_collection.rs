//! Turns `$items?->method()` into `$items->method()` when `$items` is proven a Doctrine Collection that is never
//! null.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{ExprMethodCall, IntoNode, Node};
use php_parser::token::TokenId;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::{CollectionTypes, node_address};
use rustor_base::rule::internal::nodewalk::replace;
use rustor_base::rule::internal::objecttype;
use rustor_base::rule::internal::tokens;

/// Drops the nullsafe operator on a non-null Collection.
#[derive(Default)]
pub struct RemoveNullsafeOnCollection {
    registry: Option<Arc<Registry>>,
}

impl RemoveNullsafeOnCollection {
    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(registry: Arc<Registry>) -> Self {
        RemoveNullsafeOnCollection {
            registry: Some(registry),
        }
    }
}

impl Rule for RemoveNullsafeOnCollection {
    fn name(&self) -> &'static str {
        "doctrine-remove-nullsafe-on-collection"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut dropped = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let collection_types = CollectionTypes::new(tree, self.registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                if let Node::ExprNullsafeMethodCall(call) = node
                    && call
                        .var
                        .as_ref()
                        .is_some_and(|var| collection_types.non_null_collection(var, scope))
                {
                    dropped.insert(node_address(node));
                }
            });
        }
        if dropped.is_empty() {
            return false;
        }
        replace(root, &mut |node| {
            if !dropped.contains(&node_address(node)) {
                return None;
            }
            let Node::ExprNullsafeMethodCall(call) = node else {
                return None;
            };
            let operator = call.object_operator_tkn.map(|token| {
                tokens::with_value(
                    arena,
                    &php_parser::token::Token {
                        id: TokenId::T_OBJECT_OPERATOR,
                        ..*token
                    },
                    "->",
                )
            });
            Some(
                ExprMethodCall {
                    position: call.position,
                    var: call.var.take(),
                    object_operator_tkn: operator,
                    open_curly_bracket_tkn: call.open_curly_bracket_tkn,
                    method: call.method.take(),
                    close_curly_bracket_tkn: call.close_curly_bracket_tkn,
                    open_parenthesis_tkn: call.open_parenthesis_tkn,
                    args: call.args.take(),
                    separator_tkns: call.separator_tkns.take(),
                    close_parenthesis_tkn: call.close_parenthesis_tkn,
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
    use super::RemoveNullsafeOnCollection;
    use rustor_base::testing::assert_rule;

    fn assert_applies(source: &str, expected: &str) {
        assert_rule(&RemoveNullsafeOnCollection::default(), source, expected);
    }

    #[test]
    fn drops_on_a_collection() {
        assert_applies(
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class RedundantNullsafeOnCollection
{
    /**
     * @var Collection<string>|null
     */
    public Collection $items;

    public function someMethod()
    {
        return $this->items?->contains(1);
    }
}
"#,
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class RedundantNullsafeOnCollection
{
    /**
     * @var Collection<string>|null
     */
    public Collection $items;

    public function someMethod()
    {
        return $this->items->contains(1);
    }
}
"#,
        );
    }

    #[test]
    fn keeps_on_a_nullable_collection_and_an_unknown_type() {
        let source = r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class SkipAnotherType
{
    public $items;

    public ?Collection $maybe;

    public function someMethod()
    {
        return [$this->items?->count(), $this->maybe?->count()];
    }
}
"#;
        assert_applies(source, source);
    }
}
