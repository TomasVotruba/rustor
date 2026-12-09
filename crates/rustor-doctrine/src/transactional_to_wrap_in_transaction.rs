//! Renames a statement-level `transactional()` on a proven EntityManagerInterface to `wrapInTransaction()`, a port
//! of Rector's TransactionalToWrapInTransactionRector.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::{
    ENTITY_MANAGER_INTERFACE_CLASS, is_instance, is_method, node_address, rename_method_calls,
};
use rustor_base::rule::internal::objecttype::{self, Resolver};

/// Renames transactional() whose result is unused.
#[derive(Default)]
pub struct TransactionalToWrapInTransaction {
    registry: Option<Arc<Registry>>,
}

impl TransactionalToWrapInTransaction {
    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(registry: Arc<Registry>) -> Self {
        TransactionalToWrapInTransaction {
            registry: Some(registry),
        }
    }
}

impl Rule for TransactionalToWrapInTransaction {
    fn name(&self) -> &'static str {
        "doctrine-transactional-to-wrap-in-transaction"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut renamed = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Node::StmtExpression(statement) = node else {
                    return;
                };
                let Some(call_node @ Node::ExprMethodCall(call)) = statement.expr.as_ref() else {
                    return;
                };
                if is_method(call, &["transactional"])
                    && call
                        .var
                        .as_ref()
                        .is_some_and(|expr| is_instance(&resolver, expr, scope, ENTITY_MANAGER_INTERFACE_CLASS))
                {
                    renamed.insert(node_address(call_node), "wrapInTransaction");
                }
            });
        }
        if renamed.is_empty() {
            return false;
        }
        rename_method_calls(context.arena, root, &renamed);
        true
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::TransactionalToWrapInTransaction;
    use rustor_base::classresolver::Registry;
    use rustor_base::testing::{assert_rule, with_root};

    fn assert_applies(source: &str, expected: &str) {
        let mut registry = Registry::new();
        with_root(source, |_, root| registry.collect(root));
        assert_rule(
            &TransactionalToWrapInTransaction::with_registry(Arc::new(registry)),
            source,
            expected,
        );
    }

    #[test]
    fn renames_a_transactional_call_whose_result_is_unused() {
        assert_applies(
            r"<?php
use Doctrine\ORM\EntityManagerInterface;
final class Saver
{
    public function run(EntityManagerInterface $entityManager): void
    {
        $entityManager->transactional(fn () => null);
    }
}",
            r"<?php
use Doctrine\ORM\EntityManagerInterface;
final class Saver
{
    public function run(EntityManagerInterface $entityManager): void
    {
        $entityManager->wrapInTransaction(fn () => null);
    }
}",
        );
    }

    #[test]
    fn leaves_a_used_result_and_an_unknown_receiver() {
        let source = r"<?php
use Doctrine\ORM\EntityManagerInterface;
final class Skip
{
    public function run(EntityManagerInterface $entityManager, $other)
    {
        $result = $entityManager->transactional(fn () => 0);
        $other->transactional(fn () => 0);

        return $entityManager->transactional(fn () => null);
    }
}";
        assert_applies(source, source);
    }
}
