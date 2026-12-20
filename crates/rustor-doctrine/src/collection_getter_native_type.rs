//! Declares the native Collection return type of a getter that returns a never-null Collection property.

use std::sync::Arc;

use php_parser::ast::{Node, StmtClassMethod};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::{COLLECTION_CLASS, CollectionTypes, return_locked};
use rustor_base::rule::internal::methodreturn::{file_registry, type_identifier};
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token, set_leading_trivia};
use rustor_base::rule::internal::scope::walk;

/// Turns `public function getItems(): array { return $this->items; }` into a `\Doctrine\Common\Collections\Collection`
/// return type when `$this->items` is a Collection that excludes null.
#[derive(Default)]
pub struct CollectionGetterNativeType {
    class_registry: Option<Arc<Registry>>,
}

impl CollectionGetterNativeType {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        CollectionGetterNativeType {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for CollectionGetterNativeType {
    fn name(&self) -> &'static str {
        "doctrine-collection-getter-native-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut methods = Vec::new();
        {
            let detector = CollectionTypes::new(context, root, self.class_registry.as_deref());
            let file_class_registry;
            let class_registry = match self.class_registry.as_deref() {
                Some(class_registry) => class_registry,
                None => {
                    file_class_registry = file_registry(root);
                    &file_class_registry
                }
            };
            walk(root, &mut |node, scope| {
                let Node::StmtClassMethod(method) = node else {
                    return;
                };
                let Some(Node::StmtStmtList(body)) = method.stmt.as_ref() else {
                    return;
                };
                let [Node::StmtReturn(returned)] = body.stmts.as_deref().unwrap_or_default() else {
                    return;
                };
                if method
                    .return_type
                    .as_ref()
                    .and_then(resolved_name)
                    .is_some_and(|name| name.eq_ignore_ascii_case(COLLECTION_CLASS))
                {
                    return;
                }
                let Some(returned) = returned.expr.as_ref() else {
                    return;
                };
                if detector.non_nullable_collection_property(returned, scope).is_none()
                    || return_locked(scope.class_like, method, Some(class_registry))
                {
                    return;
                }
                methods.push(&**method as *const StmtClassMethod<'_> as usize);
            });
        }
        if methods.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClassMethod(method) = node
                && methods.contains(&(&**method as *const StmtClassMethod<'_> as usize))
            {
                let mut type_node = type_identifier(arena, &format!("\\{COLLECTION_CLASS}"));
                if let Some(old) = method.return_type.as_ref().and_then(leading_token) {
                    set_leading_trivia(arena, &mut type_node, old.free_floating);
                }
                method.return_type = Some(type_node);
            }
            true
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::CollectionGetterNativeType;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&CollectionGetterNativeType::new(), source, expected);
    }

    #[test]
    fn replaces_an_array_return_type() {
        check(
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class Getter
{
    /**
     * @var Collection<int, string>
     */
    public $items;

    public function getItems(): array
    {
        return $this->items;
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class Getter
{
    /**
     * @var Collection<int, string>
     */
    public $items;

    public function getItems(): \Doctrine\Common\Collections\Collection
    {
        return $this->items;
    }
}"#,
        );
    }

    #[test]
    fn adds_a_missing_return_type() {
        check(
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class Getter
{
    private Collection $items;

    public function getItems()
    {
        return $this->items;
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class Getter
{
    private Collection $items;

    public function getItems(): \Doctrine\Common\Collections\Collection
    {
        return $this->items;
    }
}"#,
        );
    }

    #[test]
    fn skips_a_collection_return_type() {
        check(
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class Getter
{
    /** @var Collection<int, string> */
    public $items;

    public function getItems(): Collection
    {
        return $this->items;
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class Getter
{
    /** @var Collection<int, string> */
    public $items;

    public function getItems(): Collection
    {
        return $this->items;
    }
}"#,
        );
    }

    #[test]
    fn skips_a_nullable_property() {
        check(
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class Getter
{
    /** @var Collection<int, string>|null */
    public $items;

    public function getItems()
    {
        return $this->items;
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class Getter
{
    /** @var Collection<int, string>|null */
    public $items;

    public function getItems()
    {
        return $this->items;
    }
}"#,
        );
    }

    #[test]
    fn skips_a_method_a_subclass_overrides() {
        check(
            r#"<?php
use Doctrine\Common\Collections\Collection;
class Getter
{
    private Collection $items;

    public function getItems()
    {
        return $this->items;
    }
}
class Child extends Getter
{
    public function getItems()
    {
        return [];
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
class Getter
{
    private Collection $items;

    public function getItems()
    {
        return $this->items;
    }
}
class Child extends Getter
{
    public function getItems()
    {
        return [];
    }
}"#,
        );
    }
}
