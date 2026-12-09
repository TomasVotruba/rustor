//! Drops null from Collection types, a port of Rector's RemoveNullFromNullableCollectionTypeRector. The sole
//! parameter of a method and a property lose `?` on a native `?Collection`, the property its `= null` default too;
//! a property typed Collection natively loses null from its `@var` docblock. Test cases are left alone, as null may
//! come from a data provider there.
//!
//! Beyond Rector a parameter stays when it has a default, the body checks for null, or a related declaration may
//! break: an ancestor or interface declaring the method, or a subclass overriding it. A property stays unless the
//! constructor assigns it on every path, and in a mapped class unless it holds a to-many association, which the
//! mapper fills too; nor may an ancestor or subclass redeclare it.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Node, StmtClass, StmtClassMethod, StmtPropertyList};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::{self, doc_comment, property_leading_token, property_leading_token_mut};
use rustor_base::rule::internal::docclass::{self, Imports};
use rustor_base::rule::internal::doctrine::{
    COLLECTION_CLASS, DocType, DocTypeKind, is_name, is_to_many, node_address, property_locked, remove_default,
    rewrite_doc_comment, signature_locked,
};
use rustor_base::rule::internal::funccall::is_constant;
use rustor_base::rule::internal::nodeutil::name_text;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, leading_token, set_leading_trivia};
use rustor_base::rule::internal::phpunit::TestClasses;
use rustor_base::rule::internal::propertyinit::{assigned_on_every_path, has_hooks, is_mapped, variable_name};

/// What changes on one node.
enum Change {
    /// A parameter loses `?` on its type.
    Parameter,
    /// A property list loses `?` on its type and its default.
    Property,
    /// A property list's doc comment is rewritten.
    Docblock(usize, String),
}

/// Drops null from the Collection types.
#[derive(Default)]
pub struct RemoveNullFromNullableCollectionType {
    registry: Option<Arc<Registry>>,
}

impl RemoveNullFromNullableCollectionType {
    /// Proves against project-wide data that no related class declares the method or property.
    pub fn with_registry(registry: Arc<Registry>) -> Self {
        RemoveNullFromNullableCollectionType {
            registry: Some(registry),
        }
    }
}

impl Rule for RemoveNullFromNullableCollectionType {
    fn name(&self) -> &'static str {
        "doctrine-remove-null-from-nullable-collection-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changes: HashMap<usize, Change> = HashMap::new();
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
            let remover = Remover {
                registry,
                imports: docclass::collect(tree),
            };
            let test_classes = TestClasses::with_class_registry(tree, Some(registry));
            inspect(tree, &mut |node| {
                let Node::StmtClass(class) = node else {
                    return true;
                };
                if test_classes.is_test_case(class) {
                    return true;
                }
                for statement in class.stmts.iter().flatten() {
                    match statement {
                        Node::StmtClassMethod(method) => remover.method(node, method, &mut changes),
                        Node::StmtPropertyList(list) => remover.property(node, class, statement, list, &mut changes),
                        _ => {}
                    }
                }
                true
            });
        }
        if changes.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            let address = node_address(node);
            let Some(change) = changes.remove(&address) else {
                return true;
            };
            match (node, change) {
                (Node::Parameter(parameter), Change::Parameter) => {
                    parameter.r#type = parameter
                        .r#type
                        .take()
                        .map(|type_node| unwrap_nullable(arena, type_node));
                }
                (Node::StmtPropertyList(list), Change::Property) => {
                    list.r#type = list.r#type.take().map(|type_node| unwrap_nullable(arena, type_node));
                    remove_default(list);
                }
                (Node::StmtPropertyList(list), Change::Docblock(doc_index, comment)) => {
                    if let Some(carrier) = property_leading_token_mut(list) {
                        docblock::update(arena, carrier, doc_index, &comment);
                    }
                }
                _ => {}
            }
            true
        });
        true
    }
}

/// The type a `?Type` wraps, taking over its leading trivia.
fn unwrap_nullable<'a>(arena: &'a php_parser::ast::Arena, type_node: Node<'a>) -> Node<'a> {
    let trivia = leading_token(&type_node).and_then(|token| token.free_floating);
    let Node::Nullable(nullable) = type_node else {
        return type_node;
    };
    let Some(mut inner) = nullable.expr.take() else {
        return Node::Nullable(nullable);
    };
    set_leading_trivia(arena, &mut inner, trivia);
    inner
}

struct Remover<'r> {
    registry: &'r Registry,
    imports: Imports,
}

impl Remover<'_> {
    fn method(&self, class_node: &Node<'_>, method: &StmtClassMethod<'_>, changes: &mut HashMap<usize, Change>) {
        let Some([parameter_node @ Node::Parameter(parameter)]) = method.params.as_deref() else {
            return;
        };
        if parameter.default_value.is_some() {
            return;
        }
        let Some(Node::Nullable(nullable)) = parameter.r#type.as_ref() else {
            return;
        };
        if !is_name(nullable.expr.as_ref(), COLLECTION_CLASS) {
            return;
        }
        if checks_null(method.stmt.as_ref()) || signature_locked(Some(class_node), method, Some(self.registry)) {
            return;
        }
        changes.insert(node_address(parameter_node), Change::Parameter);
    }

    fn property(
        &self,
        class_node: &Node<'_>,
        class: &StmtClass<'_>,
        list_node: &Node<'_>,
        list: &StmtPropertyList<'_>,
        changes: &mut HashMap<usize, Change>,
    ) {
        if let Some(Node::Nullable(nullable)) = list.r#type.as_ref() {
            if is_name(nullable.expr.as_ref(), COLLECTION_CLASS)
                && self.always_initialized(class_node, class, list_node, list)
            {
                changes.insert(node_address(list_node), Change::Property);
            }
            return;
        }
        if !is_name(list.r#type.as_ref(), COLLECTION_CLASS) {
            return;
        }
        let Some((doc_index, comment)) = doc_comment(property_leading_token(list)) else {
            return;
        };
        let rewritten = rewrite_doc_comment(comment, &mut |tag| {
            if tag.name != "@var" || !tag.first {
                return false;
            }
            let narrowed = match tag.r#type.kind {
                DocTypeKind::Nullable => match tag.r#type.types.first() {
                    Some(inner) => inner.clone(),
                    None => return false,
                },
                DocTypeKind::Union => {
                    let kept: Vec<DocType> = tag
                        .r#type
                        .types
                        .iter()
                        .filter(|member| !member.is_identifier("null"))
                        .cloned()
                        .collect();
                    if kept.len() == tag.r#type.types.len() || kept.is_empty() {
                        return false;
                    }
                    if kept.len() == 1 {
                        kept.into_iter().next().unwrap_or_else(|| tag.r#type.clone())
                    } else {
                        DocType {
                            kind: DocTypeKind::Union,
                            name: String::new(),
                            types: kept,
                            raw: String::new(),
                        }
                    }
                }
                _ => return false,
            };
            let Some(qualified) = narrowed.fully_qualify(&self.imports) else {
                return false;
            };
            tag.r#type = qualified;
            true
        });
        if let Some(rewritten) = rewritten {
            changes.insert(node_address(list_node), Change::Docblock(doc_index, rewritten));
        }
    }

    /// Whether the property holds a value from the constructor on, so null is never read from it.
    fn always_initialized(
        &self,
        class_node: &Node<'_>,
        class: &StmtClass<'_>,
        list_node: &Node<'_>,
        list: &StmtPropertyList<'_>,
    ) -> bool {
        let Some([Node::StmtProperty(declared)]) = list.props.as_deref() else {
            return false;
        };
        if has_hooks(class) {
            return false;
        }
        let name = variable_name(declared.var.as_ref()).unwrap_or_default();
        if !assigned_on_every_path(class).contains(name) {
            return false;
        }
        if is_mapped(class_node) && !is_to_many(list_node, list, &self.imports) {
            return false;
        }
        !property_locked(class, name, self.registry)
    }
}

/// Whether a body may handle null: a null constant, an isset, empty, `??`, nullsafe access, instanceof or
/// is_null().
fn checks_null(body: Option<&Node<'_>>) -> bool {
    let Some(body) = body else {
        return false;
    };
    let mut found = false;
    inspect(body, &mut |node| {
        match node {
            Node::ExprIsset(_)
            | Node::ExprEmpty(_)
            | Node::ExprBinaryCoalesce(_)
            | Node::ExprAssignCoalesce(_)
            | Node::ExprNullsafeMethodCall(_)
            | Node::ExprNullsafePropertyFetch(_)
            | Node::ExprInstanceOf(_) => found = true,
            Node::ExprConstFetch(_) if is_constant(node, "null") => found = true,
            Node::ExprFunctionCall(call) => {
                if let Some(function @ Node::Name(_)) = call.function.as_ref()
                    && name_text(function).eq_ignore_ascii_case("is_null")
                {
                    found = true;
                }
            }
            _ => {}
        }
        !found
    });
    found
}

#[cfg(test)]
mod tests {
    use super::RemoveNullFromNullableCollectionType;
    use rustor_base::testing::assert_rule;

    fn assert_applies(source: &str, expected: &str) {
        assert_rule(&RemoveNullFromNullableCollectionType::default(), source, expected);
    }

    #[test]
    fn unwraps_a_nullable_property_and_drops_its_null_default() {
        assert_applies(
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @var Collection<int, string>|null
     */
    private ?Collection $collection = null;

    public function __construct()
    {
        $this->collection = new ArrayCollection([]);
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @var Collection<int, string>|null
     */
    private Collection $collection;

    public function __construct()
    {
        $this->collection = new ArrayCollection([]);
    }
}"#,
        );
    }

    #[test]
    fn drops_null_from_the_docblock_of_a_native_collection_property() {
        assert_applies(
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @var Collection<int, string>|null
     */
    private Collection $collection;

    public function __construct()
    {
        $this->collection = new ArrayCollection([]);
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @var \Doctrine\Common\Collections\Collection<int, string>
     */
    private Collection $collection;

    public function __construct()
    {
        $this->collection = new ArrayCollection([]);
    }
}"#,
        );
    }

    #[test]
    fn unwraps_a_nullable_docblock_of_a_native_collection_property() {
        assert_applies(
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @var ?Collection<int, string>
     */
    private Collection $collection;

    public function __construct()
    {
        $this->collection = new ArrayCollection([]);
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @var \Doctrine\Common\Collections\Collection<int, string>
     */
    private Collection $collection;

    public function __construct()
    {
        $this->collection = new ArrayCollection([]);
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_nullable_property_the_constructor_does_not_assign() {
        let source = r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @var Collection<int, string>
     */
    private ?Collection $collection;
}"#;
        assert_applies(source, source);
    }

    #[test]
    fn unwraps_the_nullable_sole_param() {
        assert_applies(
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    private $collection;

    public function setItems(?Collection $collection): void
    {
        $this->collection = $collection;
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    private $collection;

    public function setItems(Collection $collection): void
    {
        $this->collection = $collection;
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_param_next_to_another() {
        let source = r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    private $collection;

    public function setItems(?Collection $collection, int $counter = 25): void
    {
        $this->collection = $collection;
    }
}"#;
        assert_applies(source, source);
    }

    #[test]
    fn keeps_a_param_the_body_checks_for_null() {
        let source = r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    private $collection;

    public function setItems(?Collection $collection): void
    {
        $this->collection = $collection ?? new ArrayCollection();
    }
}"#;
        assert_applies(source, source);
    }

    #[test]
    fn keeps_a_param_in_a_test_case() {
        let source = r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;
final class SomeClass extends \PHPUnit\Framework\TestCase
{
    private $collection;

    public function setItems(?Collection $collection): void
    {
        $this->collection = $collection;
    }
}"#;
        assert_applies(source, source);
    }
}
