//! Drops the Doctrine ORM Configuration calls that are no-ops since ORM 3.0
//! and removed in 4.0 - port of Rector's RemoveNoOpConfigurationMethodCallRector.

use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::{is_method, remove_configuration_calls};
use rustor_base::rule::internal::nodewalk::inspect;

/// Removes `setLazyGhostObjectEnabled()` and
/// `setRejectIdCollisionInIdentityMap()` statements.
#[derive(Default)]
pub struct RemoveNoOpConfigurationMethodCall {
    class_registry: Option<Arc<Registry>>,
}

impl RemoveNoOpConfigurationMethodCall {
    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        RemoveNoOpConfigurationMethodCall {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for RemoveNoOpConfigurationMethodCall {
    fn name(&self) -> &'static str {
        "doctrine-remove-no-op-configuration-method-call"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let methods = ["setLazyGhostObjectEnabled", "setRejectIdCollisionInIdentityMap"];
        let mut called = false;
        inspect(root, &mut |node| {
            if let Node::ExprMethodCall(call) = node
                && is_method(call, &methods)
            {
                called = true;
            }
            !called
        });
        if !called {
            return false;
        }
        remove_configuration_calls(context.arena, root, self.class_registry.as_deref(), &methods);
        true
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::ast::Arena;
    use php_parser::version::Version;
    use php_parser::{Config, parse};

    use super::RemoveNoOpConfigurationMethodCall;
    use rustor_base::classresolver::Registry;
    use rustor_base::rector::{FileContext, Rule};
    use rustor_base::testing::print;

    fn check(source: &str, expected: &str) {
        let arena = Arena::new();
        let config = Config {
            version: Some(Version::new(8, 3)),
        };
        let mut root = parse(&arena, source.as_bytes(), config)
            .expect("supported version")
            .root
            .expect("root node");
        let context = FileContext::new(&arena, &mut root);
        let mut registry = Registry::new();
        registry.collect(&root);
        let before = print(&root);
        let changed = RemoveNoOpConfigurationMethodCall::with_registry(Arc::new(registry)).apply(&mut root, &context);
        let actual = print(&root);
        assert!(changed || before == actual, "rule changed the tree but returned false");
        assert_eq!(actual, expected, "\nexpected:\n{expected}\n\ngot:\n{actual}");
    }

    #[test]
    fn removes_the_no_op_calls_on_a_configuration() {
        check(
            "<?php
use Doctrine\\ORM\\Configuration;
function configure(Configuration $config): void
{
    $config->setLazyGhostObjectEnabled(true);
    $config->setRejectIdCollisionInIdentityMap(true);
    $config->setEagerFetchBatchSize(50);
}",
            "<?php
use Doctrine\\ORM\\Configuration;
function configure(Configuration $config): void
{
    $config->setEagerFetchBatchSize(50);
}",
        );
    }

    #[test]
    fn keeps_a_used_chained_side_effecting_or_unknown_call() {
        let source = "<?php
use Doctrine\\ORM\\Configuration;
use Doctrine\\ORM\\EntityManagerInterface;
function configure(Configuration $config, EntityManagerInterface $entityManager, $other): void
{
    $result = $config->setLazyGhostObjectEnabled(true);
    $entityManager->getConfiguration()->setLazyGhostObjectEnabled(true);
    $config->setLazyGhostObjectEnabled(isEnabled());
    $other->setRejectIdCollisionInIdentityMap(true);
}";
        check(source, source);
    }
}
