//! Replaces `EventManager::getListeners()` called without an event name,
//! deprecated in doctrine/event-manager 1.2, with `getAllListeners()` - port of
//! Rector's GetListenersToGetAllListenersRector.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::{is_instance, is_method, rename_method};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::objecttype::{self, Resolver};

const EVENT_MANAGER_CLASS: &str = "Doctrine\\Common\\EventManager";
/// Symfony's subclass owns a lazy-loading getAllListeners() only since
/// symfony/doctrine-bridge 4.4.48, 5.4.15 and 6.0.15.
const CONTAINER_AWARE_EVENT_MANAGER_CLASS: &str = "Symfony\\Bridge\\Doctrine\\ContainerAwareEventManager";

/// Renames `$eventManager->getListeners()` to `getAllListeners()` on a receiver
/// proven a Doctrine EventManager.
#[derive(Default)]
pub struct GetListenersToGetAllListeners {
    class_registry: Option<Arc<Registry>>,
}

impl GetListenersToGetAllListeners {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        GetListenersToGetAllListeners {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for GetListenersToGetAllListeners {
    fn name(&self) -> &'static str {
        "doctrine-get-listeners-to-get-all-listeners"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut renamed = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                if !call.args.as_deref().unwrap_or_default().is_empty() || !is_method(call, &["getListeners"]) {
                    return;
                }
                let Some(var) = call.var.as_ref() else {
                    return;
                };
                if !is_instance(&resolver, var, scope, EVENT_MANAGER_CLASS)
                    || is_instance(&resolver, var, scope, CONTAINER_AWARE_EVENT_MANAGER_CLASS)
                {
                    return;
                }
                renamed.insert(std::ptr::from_ref(&**call) as usize);
            });
        }
        if renamed.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            if let Node::ExprMethodCall(call) = node
                && renamed.contains(&(std::ptr::from_ref(&**call) as usize))
            {
                rename_method(context.arena, call, "getAllListeners");
            }
            true
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&GetListenersToGetAllListeners::new(), source, expected);
    }

    #[test]
    fn renames_a_call_without_an_event_name() {
        check(
            r#"<?php
namespace App;
use Doctrine\Common\EventManager;

final class Some
{
    public function run(EventManager $eventManager)
    {
        return $eventManager->getListeners();
    }
}
"#,
            r#"<?php
namespace App;
use Doctrine\Common\EventManager;

final class Some
{
    public function run(EventManager $eventManager)
    {
        return $eventManager->getAllListeners();
    }
}
"#,
        );
    }

    #[test]
    fn skips_a_call_with_an_event_name_the_container_aware_manager_and_an_unknown_object() {
        check(
            r#"<?php
namespace App;
use Doctrine\Common\EventManager;
use Symfony\Bridge\Doctrine\ContainerAwareEventManager;

final class Some
{
    public function run(EventManager $eventManager, ContainerAwareEventManager $containerAware, $unknown)
    {
        $eventManager->getListeners('prePersist');
        $containerAware->getListeners();
        $unknown->getListeners();
    }
}
"#,
            r#"<?php
namespace App;
use Doctrine\Common\EventManager;
use Symfony\Bridge\Doctrine\ContainerAwareEventManager;

final class Some
{
    public function run(EventManager $eventManager, ContainerAwareEventManager $containerAware, $unknown)
    {
        $eventManager->getListeners('prePersist');
        $containerAware->getListeners();
        $unknown->getListeners();
    }
}
"#,
        );
    }
}
