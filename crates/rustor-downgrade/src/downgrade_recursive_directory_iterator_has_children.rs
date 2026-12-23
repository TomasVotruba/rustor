//! Removes the parameter type of `hasChildren()` in a RecursiveDirectoryIterator subclass, which PHP before 8.0
//! declares untyped.

use std::sync::Arc;

use php_parser::ast::{Node, StmtClass};
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::remove_param_type;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect_mut;

const RECURSIVE_DIRECTORY_ITERATOR: &str = "RecursiveDirectoryIterator";

/// Removes the `hasChildren()` parameter type in RecursiveDirectoryIterator subclasses.
#[derive(Default)]
pub struct DowngradeRecursiveDirectoryIteratorHasChildren {
    registry: Option<Arc<Registry>>,
}

impl DowngradeRecursiveDirectoryIteratorHasChildren {
    /// Finds RecursiveDirectoryIterator ancestors declared in other files.
    pub fn with_registry(registry: Arc<Registry>) -> Self {
        Self {
            registry: Some(registry),
        }
    }

    fn extends_iterator(&self, class: &StmtClass<'_>) -> bool {
        if class
            .extends
            .as_ref()
            .and_then(resolved_name)
            .is_some_and(|name| name.eq_ignore_ascii_case(RECURSIVE_DIRECTORY_ITERATOR))
        {
            return true;
        }
        let class_name = attributes_resolved_name(&class.attributes).unwrap_or_default();
        self.registry.as_ref().is_some_and(|registry| {
            !class_name.is_empty() && registry.is_subtype_of(class_name, RECURSIVE_DIRECTORY_ITERATOR)
        })
    }
}

impl Rule for DowngradeRecursiveDirectoryIteratorHasChildren {
    fn name(&self) -> &'static str {
        "downgrade-recursive-directory-iterator-has-children"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["haschildren"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            if class.extends.is_none() {
                return true;
            }
            let extends_iterator = self.extends_iterator(class);
            for statement in class.stmts.iter_mut().flatten() {
                let Node::StmtClassMethod(method) = statement else {
                    continue;
                };
                if !identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("hasChildren")) {
                    continue;
                }
                if let Some(Node::Parameter(parameter)) = method.params.as_mut().and_then(|params| params.first_mut())
                    && parameter.r#type.is_some()
                    && extends_iterator
                {
                    remove_param_type(context.arena, parameter);
                    changed = true;
                }
            }
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::version::Version;

    use super::DowngradeRecursiveDirectoryIteratorHasChildren;
    use rustor_base::classresolver::Registry;
    use rustor_base::testing::{assert_rule_as, with_root};

    fn check(source: &str, expected: &str) {
        let mut registry = Registry::new();
        with_root(source, |_, root| registry.collect(root));
        assert_rule_as(
            &DowngradeRecursiveDirectoryIteratorHasChildren::with_registry(Arc::new(registry)),
            Version::new(8, 0),
            source,
            expected,
        );
    }

    #[test]
    fn removes_the_bool_type_of_has_children_in_a_direct_subclass() {
        check(
            "<?php\nclass Child extends \\RecursiveDirectoryIterator\n{\n    public function hasChildren(bool $allowLinks = false): bool\n    {\n        return true;\n    }\n}",
            "<?php\nclass Child extends \\RecursiveDirectoryIterator\n{\n    public function hasChildren($allowLinks = false): bool\n    {\n        return true;\n    }\n}",
        );
    }

    #[test]
    fn removes_the_type_in_an_indirect_subclass() {
        check(
            "<?php\nclass Base extends RecursiveDirectoryIterator {}\nclass Child extends Base\n{\n    public function hasChildren(bool $allowLinks = false): bool {}\n}",
            "<?php\nclass Base extends RecursiveDirectoryIterator {}\nclass Child extends Base\n{\n    public function hasChildren($allowLinks = false): bool {}\n}",
        );
    }

    #[test]
    fn keeps_a_class_with_another_parent() {
        let source = "<?php\nclass Child extends \\DateTime\n{\n    public function hasChildren(bool $allowLinks = false): bool {}\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_untyped_parameter_and_a_parameterless_method() {
        let source = "<?php\nclass Child extends \\RecursiveDirectoryIterator\n{\n    public function hasChildren($allowLinks = false): bool {}\n}\nclass Other extends \\RecursiveDirectoryIterator\n{\n    public function hasChildren(): bool {}\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_interface() {
        let source =
            "<?php\ninterface SomeInterface\n{\n    public function hasChildren(bool $allowLinks = false): bool;\n}";
        check(source, source);
    }
}
