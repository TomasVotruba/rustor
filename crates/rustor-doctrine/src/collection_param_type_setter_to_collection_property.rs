//! Types the parameter of a setter assigning a Collection property as `\Doctrine\Common\Collections\Collection`.

use std::sync::Arc;

use php_parser::ast::{Node, StmtClassMethod};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::{COLLECTION_CLASS, CollectionTypes, signature_locked};
use rustor_base::rule::internal::methodreturn::file_registry;
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, identifier_name};
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token, set_leading_trivia};
use rustor_base::rule::internal::scope::walk;
use rustor_base::rule::internal::tokens;

/// Turns `public function setItems($items) { $this->items = $items; }` into a Collection-typed parameter, dropping
/// its default, when `$this->items` is a Collection that excludes null.
#[derive(Default)]
pub struct CollectionParamTypeSetterToCollectionProperty {
    class_registry: Option<Arc<Registry>>,
}

impl CollectionParamTypeSetterToCollectionProperty {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        CollectionParamTypeSetterToCollectionProperty {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for CollectionParamTypeSetterToCollectionProperty {
    fn name(&self) -> &'static str {
        "doctrine-collection-param-type-setter-to-collection-property"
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
                let [Node::Parameter(parameter)] = method.params.as_deref().unwrap_or_default() else {
                    return;
                };
                if parameter.variadic_tkn.is_some()
                    || parameter.ampersand_tkn.is_some()
                    || parameter
                        .modifiers
                        .as_ref()
                        .is_some_and(|modifiers| !modifiers.is_empty())
                {
                    return;
                }
                let Some(Node::StmtStmtList(body)) = method.stmt.as_ref() else {
                    return;
                };
                let Some(Node::StmtExpression(statement)) = body.stmts.as_deref().unwrap_or_default().first() else {
                    return;
                };
                let Some(Node::ExprAssign(assign)) = statement.expr.as_ref() else {
                    return;
                };
                if !same_variable(assign.expr.as_ref(), parameter.var.as_ref()) {
                    return;
                }
                let Some(class_name) = assign
                    .var
                    .as_ref()
                    .and_then(|property| detector.non_nullable_collection_property(property, scope))
                else {
                    return;
                };
                if !class_name.eq_ignore_ascii_case(COLLECTION_CLASS)
                    || matches!(parameter.default_value, Some(Node::ExprNew(_)))
                    || signature_locked(scope.class_like, method, Some(class_registry))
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
            let Node::StmtClassMethod(method) = node else {
                return true;
            };
            if !methods.contains(&(&**method as *const StmtClassMethod<'_> as usize)) {
                return true;
            }
            let Some(Node::Parameter(parameter)) = method.params.as_mut().and_then(|params| params.first_mut()) else {
                return true;
            };
            parameter.equal_tkn = None;
            parameter.default_value = None;
            if parameter
                .r#type
                .as_ref()
                .and_then(resolved_name)
                .is_some_and(|name| name.eq_ignore_ascii_case(COLLECTION_CLASS))
            {
                return true;
            }
            let leading = match parameter.r#type.as_ref() {
                Some(type_node) => leading_token(type_node).and_then(|token| token.free_floating),
                None => {
                    let Some(variable) = parameter.var.as_mut() else {
                        return true;
                    };
                    let leading = leading_token(variable).and_then(|token| token.free_floating);
                    set_leading_trivia(arena, variable, tokens::whitespace(arena, " "));
                    leading
                }
            };
            parameter.r#type = Some(fully_qualified_name(arena, COLLECTION_CLASS, leading));
            true
        });
        true
    }
}

fn same_variable(left: Option<&Node<'_>>, right: Option<&Node<'_>>) -> bool {
    let (Some(Node::ExprVariable(left)), Some(Node::ExprVariable(right))) = (left, right) else {
        return false;
    };
    match (
        identifier_name(left.name.as_ref()),
        identifier_name(right.name.as_ref()),
    ) {
        (Some(left), Some(right)) => left == right,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::CollectionParamTypeSetterToCollectionProperty;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&CollectionParamTypeSetterToCollectionProperty::new(), source, expected);
    }

    #[test]
    fn replaces_an_array_type() {
        check(
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class Setter
{
    /**
     * @var Collection<int, string>
     */
    public $items;

    public function setItems(array $items)
    {
        $this->items = $items;
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class Setter
{
    /**
     * @var Collection<int, string>
     */
    public $items;

    public function setItems(\Doctrine\Common\Collections\Collection $items)
    {
        $this->items = $items;
    }
}"#,
        );
    }

    #[test]
    fn adds_a_missing_type_and_drops_the_default() {
        check(
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class Setter
{
    /**
     * @var Collection<int, string>
     */
    public $items;

    public function setItems($items = [])
    {
        $this->items = $items;
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class Setter
{
    /**
     * @var Collection<int, string>
     */
    public $items;

    public function setItems(\Doctrine\Common\Collections\Collection $items)
    {
        $this->items = $items;
    }
}"#,
        );
    }

    #[test]
    fn drops_the_null_default_of_a_collection() {
        check(
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class Setter
{
    /**
     * @var Collection<int, string>
     */
    public $items;

    public function setItems(Collection $items = null)
    {
        $this->items = $items;
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class Setter
{
    /**
     * @var Collection<int, string>
     */
    public $items;

    public function setItems(Collection $items)
    {
        $this->items = $items;
    }
}"#,
        );
    }

    #[test]
    fn skips_a_constructor_assigning_a_new_collection() {
        check(
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class Setter
{
    /**
     * @var Collection<int, string>
     */
    public $items;

    public function __construct($item)
    {
        $this->items = new \Doctrine\Common\Collections\ArrayCollection([]);
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class Setter
{
    /**
     * @var Collection<int, string>
     */
    public $items;

    public function __construct($item)
    {
        $this->items = new \Doctrine\Common\Collections\ArrayCollection([]);
    }
}"#,
        );
    }

    #[test]
    fn skips_the_correct_type() {
        check(
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class Setter
{
    /**
     * @var Collection<int, string>
     */
    public $items;

    public function setItems(Collection $items)
    {
        $this->items = $items;
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class Setter
{
    /**
     * @var Collection<int, string>
     */
    public $items;

    public function setItems(Collection $items)
    {
        $this->items = $items;
    }
}"#,
        );
    }
}
