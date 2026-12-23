//! Removes an interface from the extends list of an interface when an earlier listed one already extends it, as
//! PHP before 7.4 rejects inheriting the same interface twice.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Node, StmtInterface, Vec};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::inspect_mut;

/// Removes extended interfaces an earlier extended one already brings in.
#[derive(Default)]
pub struct DowngradePreviouslyImplementedInterface {
    registry: Arc<Registry>,
}

impl DowngradePreviouslyImplementedInterface {
    /// Finds the ancestors of interfaces declared in other files too.
    pub fn with_registry(registry: Arc<Registry>) -> Self {
        Self { registry }
    }
}

impl Rule for DowngradePreviouslyImplementedInterface {
    fn name(&self) -> &'static str {
        "downgrade-previously-implemented-interface"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["interface"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtInterface(interface) = node
                && interface.extends.as_ref().is_some_and(|extends| extends.len() > 1)
            {
                changed |= self.drop_repeated(arena, interface);
            }
            true
        });
        changed
    }
}

impl DowngradePreviouslyImplementedInterface {
    /// Reports whether it dropped any interface.
    fn drop_repeated<'a>(&self, arena: &'a php_parser::ast::Arena, interface: &mut StmtInterface<'a>) -> bool {
        let Some(extends) = interface.extends.as_ref() else {
            return false;
        };
        let separators = interface.extends_separator_tkns.as_deref().unwrap_or_default();
        let mut inherited: HashSet<String> = HashSet::new();
        let mut kept_indexes = std::vec::Vec::new();
        let mut kept_separators = Vec::new_in(arena);
        for (index, extend) in extends.iter().enumerate() {
            let name = resolved_name(extend);
            if name.is_some_and(|name| inherited.contains(&name.to_lowercase())) {
                continue;
            }
            if !kept_indexes.is_empty()
                && let Some(separator) = index.checked_sub(1).and_then(|previous| separators.get(previous))
            {
                kept_separators.push(*separator);
            }
            kept_indexes.push(index);
            if let Some(name) = name {
                for ancestor in self.registry.interfaces_of(name) {
                    inherited.insert(ancestor.to_lowercase());
                }
            }
        }
        if kept_indexes.len() == extends.len() {
            return false;
        }
        let Some(original) = interface.extends.take() else {
            return false;
        };
        let mut kept = Vec::new_in(arena);
        for (index, extend) in original.into_iter().enumerate() {
            if kept_indexes.contains(&index) {
                kept.push(extend);
            }
        }
        interface.extends = Some(kept);
        interface.extends_separator_tkns = Some(kept_separators);
        true
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::version::Version;

    use super::DowngradePreviouslyImplementedInterface;
    use rustor_base::classresolver::Registry;
    use rustor_base::testing::{assert_rule_as, with_root};

    fn check(source: &str, expected: &str) {
        let mut registry = Registry::new();
        with_root(source, |_, root| registry.collect(root));
        assert_rule_as(
            &DowngradePreviouslyImplementedInterface::with_registry(Arc::new(registry)),
            Version::new(8, 4),
            source,
            expected,
        );
    }

    #[test]
    fn drops_an_interface_an_earlier_one_extends() {
        check(
            "<?php\ninterface ContainerExceptionInterface extends \\Throwable {}\ninterface ExceptionInterface extends ContainerExceptionInterface, \\Throwable {}",
            "<?php\ninterface ContainerExceptionInterface extends \\Throwable {}\ninterface ExceptionInterface extends ContainerExceptionInterface {}",
        );
    }

    #[test]
    fn drops_a_grandparent_interface_in_the_middle() {
        check(
            "<?php\ninterface A {}\ninterface B extends A {}\ninterface C {}\ninterface D extends B, A, C {}",
            "<?php\ninterface A {}\ninterface B extends A {}\ninterface C {}\ninterface D extends B, C {}",
        );
    }

    #[test]
    fn keeps_an_ancestor_listed_before_its_descendant() {
        let source = "<?php\ninterface A {}\ninterface B extends A {}\ninterface D extends A, B {}";
        check(source, source);
    }

    #[test]
    fn keeps_unrelated_interfaces() {
        let source = "<?php\ninterface A {}\ninterface B {}\ninterface D extends A, B {}";
        check(source, source);
    }

    #[test]
    fn keeps_interfaces_of_unknown_ancestry() {
        let source = "<?php\ninterface D extends Vendor\\Contract, \\Throwable {}";
        check(source, source);
    }
}
