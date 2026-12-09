//! Gives a method that overrides a parent method the parent's visibility, public or protected.
//!
//! The ancestor declaring the method must sit in the same file, as must every class between it and the child, none
//! of them using a trait. A public method is narrowed to protected only when the class implements no interface.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Node, StmtClass, StmtClassMethod};
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::{privatize, visibility};

/// The method names PHP calls on its own, lowercased.
const MAGIC_METHODS: &[&str] = &[
    "__construct",
    "__destruct",
    "__call",
    "__callstatic",
    "__get",
    "__set",
    "__isset",
    "__unset",
    "__sleep",
    "__wakeup",
    "__tostring",
    "__set_state",
    "__clone",
    "__invoke",
    "__debuginfo",
    "__serialize",
    "__unserialize",
];

/// Aligns the visibility of overriding methods with their parent's.
#[derive(Default)]
pub struct MakeInheritedMethodAccessSameAsParent {
    class_registry: Option<Arc<Registry>>,
}

impl MakeInheritedMethodAccessSameAsParent {
    pub fn new() -> Self {
        Self::default()
    }

    /// Checks the interfaces a class implements against project-wide data.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        MakeInheritedMethodAccessSameAsParent {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for MakeInheritedMethodAccessSameAsParent {
    fn name(&self) -> &'static str {
        "make-inherited-method-access-same-as-parent"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let local_registry;
        let class_registry = match self.class_registry.as_deref() {
            Some(class_registry) => class_registry,
            None => {
                let mut registry = Registry::new();
                registry.collect(root);
                local_registry = registry;
                &local_registry
            }
        };

        let mut classes: HashMap<String, (&str, &StmtClass<'a>)> = HashMap::new();
        inspect(root, &mut |node| {
            if let Node::StmtClass(class) = node
                && class.name.is_some()
                && let Some(class_fqn) = attributes_resolved_name(&class.attributes)
            {
                classes.insert(class_fqn.to_lowercase(), (class_fqn, class));
            }
            true
        });

        // class address -> (method index, visibility)
        let mut changes: HashMap<usize, Vec<(usize, &'static str)>> = HashMap::new();
        for (class_key, (class_fqn, class)) in &classes {
            if class.extends.is_none() {
                continue;
            }
            let implements_nothing = class.implements.as_deref().unwrap_or_default().is_empty()
                && class_registry.interfaces_of(class_fqn).is_empty();
            for (index, statement) in class.stmts.iter().flatten().enumerate() {
                let Node::StmtClassMethod(method) = statement else {
                    continue;
                };
                let method_name = identifier_name(method.name.as_ref()).unwrap_or_default().to_lowercase();
                if method_name.is_empty() || MAGIC_METHODS.contains(&method_name.as_str()) {
                    continue;
                }
                let mut seen = HashSet::from([class_key.clone()]);
                let Some(parent_visibility) =
                    ancestor_visibility(class, &method_name, &classes, class_registry, &mut seen)
                else {
                    continue;
                };
                let current = method_visibility(method);
                if current == parent_visibility || (current == "public" && !implements_nothing) {
                    continue;
                }
                changes
                    .entry(std::ptr::from_ref(*class) as usize)
                    .or_default()
                    .push((index, parent_visibility));
            }
        }
        drop(classes);
        if changes.is_empty() {
            return false;
        }

        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            let Some(class_changes) = changes.get(&(std::ptr::from_ref(&**class) as usize)) else {
                return true;
            };
            for &(index, keyword) in class_changes {
                if let Some(Node::StmtClassMethod(method)) = class.stmts.as_mut().and_then(|stmts| stmts.get_mut(index))
                {
                    visibility::set(arena, &mut method.modifiers, Some(&mut method.function_tkn), keyword);
                }
            }
            true
        });
        true
    }
}

/// The visibility of the nearest ancestor declaring the method public or protected, walking only classes declared
/// once, in this file and without traits.
fn ancestor_visibility<'t, 'a>(
    mut class: &'t StmtClass<'a>,
    method_name: &str,
    classes: &HashMap<String, (&str, &'t StmtClass<'a>)>,
    class_registry: &Registry,
    seen: &mut HashSet<String>,
) -> Option<&'static str> {
    while let Some(extends) = class.extends.as_ref() {
        let parent_fqn = resolved_name(extends)?;
        let parent_key = parent_fqn.to_lowercase();
        if seen.contains(&parent_key) || !class_registry.is_unique(parent_fqn) {
            return None;
        }
        seen.insert(parent_key.clone());
        let (_, parent) = classes.get(&parent_key)?;
        if uses_trait(parent) {
            return None;
        }
        for statement in parent.stmts.iter().flatten() {
            let Node::StmtClassMethod(method) = statement else {
                continue;
            };
            if identifier_name(method.name.as_ref()).unwrap_or_default().to_lowercase() != method_name {
                continue;
            }
            // a private method is not inherited, so it is no constraint
            let parent_visibility = method_visibility(method);
            if parent_visibility != "private" {
                return Some(parent_visibility);
            }
        }
        class = parent;
    }
    None
}

fn uses_trait(class: &StmtClass<'_>) -> bool {
    class
        .stmts
        .iter()
        .flatten()
        .any(|statement| matches!(statement, Node::StmtTraitUse(_)))
}

fn method_visibility(method: &StmtClassMethod<'_>) -> &'static str {
    privatize::visibility(method.modifiers.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&MakeInheritedMethodAccessSameAsParent::new(), source, expected);
    }

    #[test]
    fn narrows_a_public_override_of_a_protected_method() {
        check(
            "<?php\nclass Child extends Base {\n    public function run() {}\n}\nclass Base {\n    protected function run() {}\n}",
            "<?php\nclass Child extends Base {\n    protected function run() {}\n}\nclass Base {\n    protected function run() {}\n}",
        );
    }

    #[test]
    fn adds_the_visibility_to_a_method_without_one() {
        check(
            "<?php\nclass Child extends Base {\n    static function run() {}\n}\nclass Base {\n    protected static function run() {}\n}",
            "<?php\nclass Child extends Base {\n    protected static function run() {}\n}\nclass Base {\n    protected static function run() {}\n}",
        );
    }

    #[test]
    fn reads_the_method_from_a_grandparent() {
        check(
            "<?php\nclass Child extends Middle {\n    public function run() {}\n}\nclass Middle extends Base {}\nclass Base {\n    protected function run() {}\n}",
            "<?php\nclass Child extends Middle {\n    protected function run() {}\n}\nclass Middle extends Base {}\nclass Base {\n    protected function run() {}\n}",
        );
    }

    #[test]
    fn keeps_a_class_implementing_an_interface() {
        let source = "<?php\nclass Child extends Base implements Runner {\n    public function run() {}\n}\nclass Base {\n    protected function run() {}\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_override_of_a_private_method() {
        let source = "<?php\nclass Child extends Base {\n    public function run() {}\n}\nclass Base {\n    private function run() {}\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_parent_from_another_file() {
        let source = "<?php\nclass Child extends Base {\n    public function run() {}\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_parent_using_a_trait() {
        let source = "<?php\nclass Child extends Middle {\n    public function run() {}\n}\nclass Middle extends Base {\n    use RunTrait;\n}\nclass Base {\n    protected function run() {}\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_magic_method() {
        let source = "<?php\nclass Child extends Base {\n    public function __construct() {}\n}\nclass Base {\n    protected function __construct() {}\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_anonymous_class() {
        let source = "<?php\n$child = new class extends Base {\n    public function run() {}\n};\nclass Base {\n    protected function run() {}\n}";
        check(source, source);
    }
}
