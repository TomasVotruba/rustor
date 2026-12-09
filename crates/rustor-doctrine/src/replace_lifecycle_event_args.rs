//! Narrows the generic LifecycleEventArgs parameter of a lifecycle callback to the dedicated event args class, a
//! port of Rector's ReplaceLifecycleEventArgsByDedicatedEventArgsRector: `prePersist(LifecycleEventArgs $args)`
//! becomes `prePersist(\Doctrine\ORM\Event\PrePersistEventArgs $args)`, for each of the seven lifecycle events.
//!
//! Beyond Rector it leaves alone a method a parent class or an interface may declare, where narrowing the
//! parameter type would break the signature.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classscope::Kind;
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, identifier_name};
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token};
use rustor_base::rule::internal::objecttype::{self, Resolver, Scope};

const LIFECYCLE_EVENT_ARGS_CLASS: &str = "Doctrine\\ORM\\Event\\LifecycleEventArgs";

const EVENT_CLASSES: [(&str, &str); 7] = [
    ("prePersist", "Doctrine\\ORM\\Event\\PrePersistEventArgs"),
    ("preUpdate", "Doctrine\\ORM\\Event\\PreUpdateEventArgs"),
    ("preRemove", "Doctrine\\ORM\\Event\\PreRemoveEventArgs"),
    ("postPersist", "Doctrine\\ORM\\Event\\PostPersistEventArgs"),
    ("postUpdate", "Doctrine\\ORM\\Event\\PostUpdateEventArgs"),
    ("postRemove", "Doctrine\\ORM\\Event\\PostRemoveEventArgs"),
    ("postLoad", "Doctrine\\ORM\\Event\\PostLoadEventArgs"),
];

/// Vendor interfaces a listener implements that declare no lifecycle callback.
const INTERFACES_WITHOUT_CALLBACKS: [&str; 2] = [
    "doctrine\\common\\eventsubscriber",
    "doctrine\\bundle\\doctrinebundle\\eventsubscriber\\eventsubscriberinterface",
];

/// Narrows the event args of the lifecycle callbacks.
#[derive(Default)]
pub struct ReplaceLifecycleEventArgs {
    registry: Option<Arc<Registry>>,
    collector: Option<Arc<Collector>>,
}

impl ReplaceLifecycleEventArgs {
    /// Reads the class hierarchy and interface methods declared in other files.
    pub fn with_collector(registry: Option<Arc<Registry>>, collector: Option<Arc<Collector>>) -> Self {
        ReplaceLifecycleEventArgs { registry, collector }
    }
}

impl Rule for ReplaceLifecycleEventArgs {
    fn name(&self) -> &'static str {
        "doctrine-replace-lifecycle-event-args"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut narrowed: HashMap<usize, &str> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let file_registry;
            let registry = match self.registry.as_deref() {
                Some(registry) => registry,
                None => {
                    let mut collected = Registry::new();
                    collected.collect(tree);
                    file_registry = collected;
                    &file_registry
                }
            };
            let file_collector;
            let collector = match self.collector.as_deref() {
                Some(collector) => collector,
                None => {
                    let mut collected = Collector::new();
                    collected.collect(tree);
                    file_collector = collected;
                    &file_collector
                }
            };
            let resolver = Resolver::with_class_registry(tree, Some(registry));
            objecttype::walk(tree, &mut |node, scope| {
                let Node::StmtClassMethod(method) = node else {
                    return;
                };
                let name = identifier_name(method.name.as_ref()).unwrap_or_default();
                let Some((_, event_class)) = EVENT_CLASSES.iter().find(|(event, _)| *event == name) else {
                    return;
                };
                if !is_own_method(scope, name, registry, collector) {
                    return;
                }
                for parameter in method.params.iter().flatten() {
                    if let Node::Parameter(typed) = parameter
                        && is_generic_event_args(typed.r#type.as_ref(), &resolver, scope)
                    {
                        narrowed.insert(node_address(parameter), event_class);
                    }
                }
            });
        }
        if narrowed.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            let address = node_address(node);
            if let Node::Parameter(parameter) = node
                && let Some(event_class) = narrowed.get(&address)
            {
                let trivia = parameter
                    .r#type
                    .as_ref()
                    .and_then(leading_token)
                    .and_then(|token| token.free_floating);
                parameter.r#type = Some(fully_qualified_name(arena, event_class, trivia));
            }
            true
        });
        true
    }
}

/// Whether the parameter is typed LifecycleEventArgs or a subtype that is none of the dedicated classes.
fn is_generic_event_args<'t, 'a>(
    type_node: Option<&Node<'_>>,
    resolver: &Resolver<'t, 'a, '_>,
    scope: &Scope<'t, 'a>,
) -> bool {
    let Some(type_node @ (Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_))) = type_node else {
        return false;
    };
    let Some(names) = resolver.type_names(type_node, scope) else {
        return false;
    };
    let [name] = names.as_slice() else {
        return false;
    };
    resolver.is_subtype(name, LIFECYCLE_EVENT_ARGS_CLASS)
        && !EVENT_CLASSES
            .iter()
            .any(|(_, event_class)| resolver.is_subtype(name, event_class))
}

/// Whether no parent class or interface declares the class method.
fn is_own_method(scope: &Scope<'_, '_>, method_name: &str, registry: &Registry, collector: &Collector) -> bool {
    if scope.kind != Kind::Class {
        return false;
    }
    if !scope.parent_name.is_empty() {
        let (found, resolvable) = registry.inherits_visible_method(&scope.parent_name, method_name);
        if found || !resolvable {
            return false;
        }
    }
    registry.interfaces_of(&scope.class_name).iter().all(|interface_name| {
        INTERFACES_WITHOUT_CALLBACKS.contains(&interface_name.to_lowercase().as_str())
            || (registry.is_interface(interface_name)
                && collector.declared_method(interface_name, method_name).is_none())
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::ReplaceLifecycleEventArgs;
    use rustor_base::classresolver::Registry;
    use rustor_base::testing::{assert_rule, with_root};

    fn assert_applies(source: &str, expected: &str) {
        let mut registry = Registry::new();
        with_root(source, |_, root| registry.collect(root));
        assert_rule(
            &ReplaceLifecycleEventArgs::with_collector(Some(Arc::new(registry)), None),
            source,
            expected,
        );
    }

    #[test]
    fn narrows_the_generic_args_of_a_lifecycle_callback() {
        assert_applies(
            r#"<?php
use Doctrine\ORM\Event\LifecycleEventArgs;
class PrePersistExample
{
    public function prePersist(LifecycleEventArgs $args)
    {
    }
    public function postLoad(LifecycleEventArgs $args)
    {
    }
    public function other(LifecycleEventArgs $args)
    {
    }
}"#,
            r#"<?php
use Doctrine\ORM\Event\LifecycleEventArgs;
class PrePersistExample
{
    public function prePersist(\Doctrine\ORM\Event\PrePersistEventArgs $args)
    {
    }
    public function postLoad(\Doctrine\ORM\Event\PostLoadEventArgs $args)
    {
    }
    public function other(LifecycleEventArgs $args)
    {
    }
}"#,
        );
    }

    #[test]
    fn leaves_dedicated_args_untouched() {
        let source = r#"<?php
use Doctrine\ORM\Event\PrePersistEventArgs;
class PrePersistExample
{
    public function prePersist(PrePersistEventArgs $args)
    {
    }
}"#;
        assert_applies(source, source);
    }

    #[test]
    fn leaves_a_method_an_unknown_parent_may_declare_untouched() {
        let source = r#"<?php
use Doctrine\ORM\Event\LifecycleEventArgs;
class PrePersistExample extends VendorListener
{
    public function prePersist(LifecycleEventArgs $args)
    {
    }
}"#;
        assert_applies(source, source);
    }

    #[test]
    fn leaves_a_method_an_interface_declares_untouched() {
        let source = r#"<?php
use Doctrine\ORM\Event\LifecycleEventArgs;
interface PersistListener
{
    public function prePersist(LifecycleEventArgs $args);
}
class PrePersistExample implements PersistListener
{
    public function prePersist(LifecycleEventArgs $args)
    {
    }
}"#;
        assert_applies(source, source);
    }
}
