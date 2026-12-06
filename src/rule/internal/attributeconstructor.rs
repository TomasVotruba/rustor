//! Resolves the constructor parameter names of the class an attribute instantiates, for the rules that name or sort
//! attribute arguments without reflection. Only a class declared in the scanned files, with a non-variadic
//! constructor of its own or inherited from scanned parents, is resolved.

use php_parser::ast::{Attribute, Node};
use php_parser::visitor::nsresolver::resolved_name;

use crate::classresolver::Registry;

/// Looks attribute classes up in a class registry.
pub struct Resolver<'r> {
    shared: Option<&'r Registry>,
    owned: Registry,
}

impl<'r> Resolver<'r> {
    /// Uses the project-wide registry, or one built from root alone when there is none.
    pub fn new(root: &Node<'_>, class_registry: Option<&'r Registry>) -> Self {
        let mut owned = Registry::new();
        if class_registry.is_none() {
            owned.collect(root);
        }
        Resolver {
            shared: class_registry,
            owned,
        }
    }

    /// The attribute constructor's parameter names in declaration order, without the leading `$`.
    pub fn parameter_names(&self, attribute: &Attribute<'_>) -> Option<Vec<String>> {
        let class_fqn = attribute.name.as_ref().and_then(resolved_name)?;
        let registry = self.shared.unwrap_or(&self.owned);
        let names =
            registry.lookup_method_parameter_names(class_fqn.strip_prefix('\\').unwrap_or(class_fqn), "__construct")?;
        names
            .iter()
            .map(|name| (!name.is_empty()).then(|| name.strip_prefix('$').unwrap_or(name).to_string()))
            .collect()
    }
}
