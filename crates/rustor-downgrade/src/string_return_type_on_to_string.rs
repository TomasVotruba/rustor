//! Adds `: string` to an untyped __toString() whose parent class declares the return type: PHP 8.0 lets a child
//! omit it, earlier versions reject the override.

use std::sync::Arc;

use php_parser::ast::Node;
use php_parser::visitor::nsresolver::attributes_resolved_name;

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::methodreturn::add_type;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect_mut;

/// Types __toString() as string where an ancestor does.
pub struct StringReturnTypeOnToString {
    signatures: Arc<Collector>,
}

impl StringReturnTypeOnToString {
    pub fn with_collector(signatures: Arc<Collector>) -> Self {
        StringReturnTypeOnToString { signatures }
    }
}

impl Rule for StringReturnTypeOnToString {
    fn name(&self) -> &'static str {
        "downgrade-string-return-type-on-to-string"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["__tostring"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            if class.extends.is_none() {
                return true;
            }
            let Some(class_name) = attributes_resolved_name(&class.attributes).filter(|name| !name.is_empty()) else {
                return true;
            };
            for statement in class.stmts.iter_mut().flatten() {
                let Node::StmtClassMethod(method) = statement else {
                    continue;
                };
                if method.return_type.is_some() {
                    continue;
                }
                let Some(name) = identifier_name(method.name.as_ref()) else {
                    continue;
                };
                if !name.eq_ignore_ascii_case("__toString") {
                    continue;
                }
                if self.signatures.inherited_return_type(class_name, name).is_some() {
                    add_type(arena, method, "string");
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

    use super::StringReturnTypeOnToString;
    use rustor_base::classsignature::Collector;
    use rustor_base::testing::{assert_rule_as, with_root};

    fn check(source: &str, expected: &str) {
        let mut collector = Collector::new();
        with_root(source, |_, root| collector.collect(root));
        assert_rule_as(
            &StringReturnTypeOnToString::with_collector(Arc::new(collector)),
            Version::new(8, 0),
            source,
            expected,
        );
    }

    #[test]
    fn adds_string_where_the_parent_declares_it() {
        check(
            "<?php\nabstract class ParentClass\n{\n    public function __toString(): string\n    {\n        return 'value';\n    }\n}\nclass ChildClass extends ParentClass\n{\n    public function __toString()\n    {\n        return 'value';\n    }\n}",
            "<?php\nabstract class ParentClass\n{\n    public function __toString(): string\n    {\n        return 'value';\n    }\n}\nclass ChildClass extends ParentClass\n{\n    public function __toString(): string\n    {\n        return 'value';\n    }\n}",
        );
    }

    #[test]
    fn adds_string_where_a_grandparent_declares_it() {
        check(
            "<?php\nclass First\n{\n    public function __toString(): string {}\n}\nclass Second extends First {}\nclass Third extends Second\n{\n    public function __toString() {}\n}",
            "<?php\nclass First\n{\n    public function __toString(): string {}\n}\nclass Second extends First {}\nclass Third extends Second\n{\n    public function __toString(): string {}\n}",
        );
    }

    #[test]
    fn keeps_a_child_of_an_untyped_parent() {
        check(
            "<?php\nclass ParentClass\n{\n    public function __toString() {}\n}\nclass ChildClass extends ParentClass\n{\n    public function __toString() {}\n}",
            "<?php\nclass ParentClass\n{\n    public function __toString() {}\n}\nclass ChildClass extends ParentClass\n{\n    public function __toString() {}\n}",
        );
    }

    #[test]
    fn keeps_a_child_of_an_unknown_parent() {
        check(
            "<?php\nclass ChildClass extends ParentClass\n{\n    public function __toString() {}\n}",
            "<?php\nclass ChildClass extends ParentClass\n{\n    public function __toString() {}\n}",
        );
    }
}
