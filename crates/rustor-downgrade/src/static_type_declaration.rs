//! Moves a `static` return type, which PHP 8.0 introduced, into a `@return static` docblock tag.
//!
//! Where Rector would swap in the class type a parent method declares, the method is left alone: a parent that
//! types the method keeps the child's override from going untyped, and only the parent's exact type would do.

use std::sync::Arc;

use php_parser::ast::{Node, StmtClassMethod};
use php_parser::visitor::nsresolver::attributes_resolved_name;

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::arraydoc::tag_type;
use rustor_base::rule::internal::docblock::{add_tags, method_leading_token, method_leading_token_mut};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect_mut;

/// Replaces the static return type with a docblock tag.
pub struct StaticTypeDeclaration {
    signatures: Arc<Collector>,
}

impl StaticTypeDeclaration {
    pub fn with_collector(signatures: Arc<Collector>) -> Self {
        StaticTypeDeclaration { signatures }
    }

    fn parent_types_method(&self, class_name: &str, method: &StmtClassMethod<'_>) -> bool {
        let Some(name) = identifier_name(method.name.as_ref()) else {
            return true;
        };
        self.signatures
            .parent_method(class_name, name)
            .is_some_and(|parent| !parent.return_type.text.is_empty())
    }
}

impl Rule for StaticTypeDeclaration {
    fn name(&self) -> &'static str {
        "downgrade-static-type-declaration"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["static"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let (statements, class_name) = match node {
                Node::StmtClass(class) => (&mut class.stmts, attributes_resolved_name(&class.attributes)),
                Node::StmtTrait(class_like) => (&mut class_like.stmts, None),
                Node::StmtInterface(class_like) => (&mut class_like.stmts, None),
                Node::StmtEnum(class_like) => (&mut class_like.stmts, None),
                _ => return true,
            };
            let class_name = class_name.unwrap_or_default();
            for statement in statements.iter_mut().flatten() {
                let Node::StmtClassMethod(method) = statement else {
                    continue;
                };
                if !is_static(method.return_type.as_ref()) {
                    continue;
                }
                if !class_name.is_empty() && self.parent_types_method(class_name, method) {
                    continue;
                }
                if tag_type(method_leading_token(method), "@return", "").is_some_and(|existing| existing.is_empty()) {
                    add_tags(arena, method_leading_token_mut(method), &["@return static"]);
                }
                method.return_type = None;
                method.colon_tkn = None;
                changed = true;
            }
            true
        });
        changed
    }
}

fn is_static(type_node: Option<&Node<'_>>) -> bool {
    identifier_name(type_node).is_some_and(|name| name.eq_ignore_ascii_case("static"))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::version::Version;

    use super::StaticTypeDeclaration;
    use rustor_base::classsignature::Collector;
    use rustor_base::testing::{assert_rule_as, with_root};

    fn check(source: &str, expected: &str) {
        let mut collector = Collector::new();
        with_root(source, |_, root| collector.collect(root));
        assert_rule_as(
            &StaticTypeDeclaration::with_collector(Arc::new(collector)),
            Version::new(8, 0),
            source,
            expected,
        );
    }

    #[test]
    fn moves_the_static_return_type_to_a_new_docblock() {
        check(
            "<?php\nclass SomeClass\n{\n    public function getStatic(): static\n    {\n        return new static();\n    }\n}",
            "<?php\nclass SomeClass\n{\n    /**\n     * @return static\n     */\n    public function getStatic()\n    {\n        return new static();\n    }\n}",
        );
    }

    #[test]
    fn appends_the_tag_to_an_existing_docblock_in_a_trait() {
        check(
            "<?php\ntrait SomeTrait\n{\n    /**\n     * The best one\n     */\n    public function getStatic(): static\n    {\n    }\n}",
            "<?php\ntrait SomeTrait\n{\n    /**\n     * The best one\n     * @return static\n     */\n    public function getStatic()\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_an_existing_return_tag() {
        check(
            "<?php\nclass SomeClass\n{\n    /**\n     * @return static\n     */\n    public function getStatic(): static\n    {\n    }\n}",
            "<?php\nclass SomeClass\n{\n    /**\n     * @return static\n     */\n    public function getStatic()\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_self_and_nullable_static() {
        check(
            "<?php\nclass SomeClass\n{\n    public function first(): self {}\n    public function second(): ?static {}\n}",
            "<?php\nclass SomeClass\n{\n    public function first(): self {}\n    public function second(): ?static {}\n}",
        );
    }

    #[test]
    fn keeps_an_override_of_a_typed_parent_method() {
        check(
            "<?php\nclass ParentClass\n{\n    public function create(): ParentClass {}\n}\nclass ChildClass extends ParentClass\n{\n    public function create(): static {}\n}",
            "<?php\nclass ParentClass\n{\n    public function create(): ParentClass {}\n}\nclass ChildClass extends ParentClass\n{\n    public function create(): static {}\n}",
        );
    }
}
