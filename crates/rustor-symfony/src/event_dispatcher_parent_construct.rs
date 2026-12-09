//! Adds the missing `parent::__construct()` call to the constructor of an EventDispatcher subclass - port of
//! Rector's EventDispatcherParentConstructRector.
//!
//! Rector acts on any EventDispatcherInterface implementation with a parent. Here the parent must be Symfony's
//! EventDispatcher, whose constructor takes no arguments, or a project class extending it that declares no
//! constructor of its own on the way.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Node, StmtClassMethod};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classscope::Kind;
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, token_text};
use rustor_base::rule::internal::objecttype;
use rustor_base::rule::internal::symfony::append_statement;

const EVENT_DISPATCHER: &str = "Symfony\\Component\\EventDispatcher\\EventDispatcher";

/// Appends `parent::__construct();` to an EventDispatcher constructor that does not call it.
#[derive(Default)]
pub struct EventDispatcherParentConstruct {
    class_registry: Option<Arc<Registry>>,
}

impl EventDispatcherParentConstruct {
    /// Proves parents declared in other files.
    pub fn with_registry(class_registry: Option<Arc<Registry>>) -> Self {
        EventDispatcherParentConstruct { class_registry }
    }

    fn extends_event_dispatcher(&self, parent_name: &str) -> bool {
        if parent_name.is_empty() {
            return false;
        }
        if parent_name.eq_ignore_ascii_case(EVENT_DISPATCHER) {
            return true;
        }
        let Some(registry) = self.class_registry.as_deref() else {
            return false;
        };
        if !registry.is_subtype_of(parent_name, EVENT_DISPATCHER) {
            return false;
        }
        let (declared, _) = registry.inherits_visible_method(parent_name, "__construct");
        !declared
    }
}

impl Rule for EventDispatcherParentConstruct {
    fn name(&self) -> &'static str {
        "symfony-event-dispatcher-parent-construct"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut constructors: HashSet<usize> = HashSet::new();
        {
            let tree: &Node<'a> = root;
            objecttype::walk(tree, &mut |node, scope| {
                let Node::StmtClassMethod(method) = node else {
                    return;
                };
                if scope.kind != Kind::Class || !is_constructor(method) {
                    return;
                }
                if !self.extends_event_dispatcher(&scope.parent_name) || calls_parent_constructor(node) {
                    return;
                }
                constructors.insert(node_address(node));
            });
        }
        if constructors.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            if !constructors.contains(&node_address(node)) {
                return true;
            }
            if let Node::StmtClassMethod(method) = node {
                append_statement(arena, method, "parent::__construct();");
            }
            true
        });
        true
    }
}

fn is_constructor(method: &StmtClassMethod<'_>) -> bool {
    identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("__construct"))
}

fn calls_parent_constructor(method: &Node<'_>) -> bool {
    let mut found = false;
    inspect(method, &mut |node| {
        if found {
            return false;
        }
        let Node::ExprStaticCall(call) = node else {
            return true;
        };
        let is_parent = matches!(call.class.as_ref(), Some(class @ Node::Name(_)) if token_text(class).eq_ignore_ascii_case("parent"));
        if is_parent && identifier_name(call.call.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("__construct"))
        {
            found = true;
        }
        true
    });
    found
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::ast::Arena;
    use php_parser::version::Version;
    use php_parser::{Config, parse};

    use super::EventDispatcherParentConstruct;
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
        let changed =
            EventDispatcherParentConstruct::with_registry(Some(Arc::new(registry))).apply(&mut root, &context);
        let actual = print(&root);
        assert!(
            changed || before == actual,
            "the rule changed the tree but reported no change"
        );
        assert_eq!(actual, expected, "\nexpected:\n{expected}\n\ngot:\n{actual}");
    }

    #[test]
    fn appends_the_parent_constructor_call() {
        check(
            r#"<?php
use Symfony\Component\EventDispatcher\EventDispatcher;
final class SomeEventDispatcher extends EventDispatcher
{
    public function __construct()
    {
        echo 'here is missing parent call';
    }
}"#,
            r#"<?php
use Symfony\Component\EventDispatcher\EventDispatcher;
final class SomeEventDispatcher extends EventDispatcher
{
    public function __construct()
    {
        echo 'here is missing parent call';
        parent::__construct();
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_constructor_already_calling_the_parent_untouched() {
        check(
            r#"<?php
use Symfony\Component\EventDispatcher\EventDispatcher;
final class SkipHasAlready extends EventDispatcher
{
    public function __construct()
    {
        parent::__construct();
        echo 'here';
    }
}"#,
            r#"<?php
use Symfony\Component\EventDispatcher\EventDispatcher;
final class SkipHasAlready extends EventDispatcher
{
    public function __construct()
    {
        parent::__construct();
        echo 'here';
    }
}"#,
        );
    }

    #[test]
    fn leaves_an_implementation_without_a_parent_untouched() {
        check(
            r#"<?php
use Symfony\Component\EventDispatcher\EventDispatcherInterface;
final class SkipNoParent implements EventDispatcherInterface
{
    public function __construct()
    {
        echo 'here';
    }
}"#,
            r#"<?php
use Symfony\Component\EventDispatcher\EventDispatcherInterface;
final class SkipNoParent implements EventDispatcherInterface
{
    public function __construct()
    {
        echo 'here';
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_parent_declaring_its_own_constructor_untouched() {
        check(
            r#"<?php
use Symfony\Component\EventDispatcher\EventDispatcher;
abstract class BaseDispatcher extends EventDispatcher
{
    public function __construct(string $name)
    {
        parent::__construct();
    }
}
final class SomeDispatcher extends BaseDispatcher
{
    public function __construct()
    {
        echo 'here';
    }
}"#,
            r#"<?php
use Symfony\Component\EventDispatcher\EventDispatcher;
abstract class BaseDispatcher extends EventDispatcher
{
    public function __construct(string $name)
    {
        parent::__construct();
    }
}
final class SomeDispatcher extends BaseDispatcher
{
    public function __construct()
    {
        echo 'here';
    }
}"#,
        );
    }

    #[test]
    fn appends_the_call_below_a_project_parent_without_a_constructor() {
        check(
            r#"<?php
use Symfony\Component\EventDispatcher\EventDispatcher;
abstract class BaseDispatcher extends EventDispatcher
{
}
final class SomeDispatcher extends BaseDispatcher
{
    public function __construct()
    {
        echo 'here';
    }
}"#,
            r#"<?php
use Symfony\Component\EventDispatcher\EventDispatcher;
abstract class BaseDispatcher extends EventDispatcher
{
}
final class SomeDispatcher extends BaseDispatcher
{
    public function __construct()
    {
        echo 'here';
        parent::__construct();
    }
}"#,
        );
    }
}
