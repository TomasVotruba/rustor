//! Initializes the collections of a Doctrine entity in its constructor - port
//! of Rector's InitializeCollectionInConstructorRector. A to-many property, or
//! one typed Collection, of an entity, embeddable or ODM document loses its
//! default and gets `$this->items = new
//! \Doctrine\Common\Collections\ArrayCollection();` at the top of the
//! constructor, which is created when missing.
//!
//! Unlike Rector it leaves a class whose parent constructor is unknown or takes
//! arguments, and a property the constructor assigns anywhere.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Node, StmtClass};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classmember::parse_members;
use rustor_base::rule::internal::docclass::{self, Imports};
use rustor_base::rule::internal::doctrine::{ARRAY_COLLECTION_CLASS, COLLECTION_CLASS, is_entity_like, is_to_many};
use rustor_base::rule::internal::localcallee::{each_class, is_this};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{indentation, inspect, inspect_mut};
use rustor_base::rule::internal::objecttype::Resolver;
use rustor_base::rule::internal::propertyinit::{has_modifier, variable_name};

const TEST_CASE_CLASS: &str = "PHPUnit\\Framework\\TestCase";

/// Where the assigns of a class go.
enum Target {
    /// Prepended to the body of the existing constructor, at the indentation.
    Prepend(String),
    /// A new constructor appended to the class, at the indentation, calling the
    /// parent one first when set.
    Append(String, bool),
}

/// The edits of one class.
struct ClassEdit {
    /// The properties losing their default, by address.
    stripped: HashSet<usize>,
    initialized: Vec<String>,
    target: Target,
}

/// Initializes entity collections in the constructor.
#[derive(Default)]
pub struct InitializeCollectionInConstructor {
    class_registry: Option<Arc<Registry>>,
}

impl InitializeCollectionInConstructor {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        InitializeCollectionInConstructor {
            class_registry: Some(class_registry),
        }
    }

    /// Whether a created constructor must call the parent one; none when the
    /// parent is unknown or its constructor takes arguments.
    fn parent_constructor(&self, class: &StmtClass<'_>) -> Option<bool> {
        let Some(extends) = class.extends.as_ref() else {
            return Some(false);
        };
        let parent_name = resolved_name(extends)?;
        let registry = self.class_registry.as_deref()?;
        let (found, resolvable) = registry.inherits_visible_method(parent_name, "__construct");
        if !resolvable {
            return None;
        }
        if !found {
            return Some(false);
        }
        registry
            .lookup_method_parameter_names(parent_name, "__construct")
            .is_some_and(<[String]>::is_empty)
            .then_some(true)
    }

    fn class_edit(
        &self,
        class_node: &Node<'_>,
        class: &StmtClass<'_>,
        resolver: &Resolver<'_, '_, '_>,
        imports: &Imports,
    ) -> Option<ClassEdit> {
        let class_name = resolved_name(class_node)?;
        if class.name.is_none()
            || has_modifier(class.modifiers.as_deref(), "abstract")
            || !is_entity_like(class_node, class, imports)
        {
            return None;
        }
        if resolver.is_subtype(class_name, TEST_CASE_CLASS) {
            return None;
        }
        let constructor = class.stmts.iter().flatten().find(|statement| {
            matches!(statement, Node::StmtClassMethod(method)
                if identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("__construct")))
        });
        let call_parent = match constructor {
            Some(_) => false,
            None => self.parent_constructor(class)?,
        };

        let mut stripped = HashSet::new();
        let mut initialized = Vec::new();
        for statement in class.stmts.iter().flatten() {
            let Node::StmtPropertyList(list) = statement else {
                continue;
            };
            let [Node::StmtProperty(property)] = list.props.as_deref().unwrap_or_default() else {
                continue;
            };
            if has_modifier(list.modifiers.as_deref(), "static") {
                continue;
            }
            if !is_to_many(statement, list, imports) && !list.r#type.as_ref().is_some_and(is_collection_typed) {
                continue;
            }
            stripped.insert(std::ptr::from_ref(&**property) as usize);
            let Some(name) = variable_name(property.var.as_ref()) else {
                continue;
            };
            if constructor.is_some_and(|constructor| assigns_property(constructor, name)) {
                continue;
            }
            initialized.push(name.to_string());
        }
        let target = match constructor {
            Some(constructor) => {
                let mut indent = format!("{}    ", indentation(constructor));
                if let Node::StmtClassMethod(method) = constructor
                    && let Some(Node::StmtStmtList(body)) = method.stmt.as_ref()
                    && let Some(first) = body.stmts.as_deref().unwrap_or_default().first()
                {
                    indent = indentation(first);
                }
                Target::Prepend(indent)
            }
            None => {
                let indent = class
                    .stmts
                    .as_deref()
                    .unwrap_or_default()
                    .first()
                    .map_or_else(|| "    ".to_string(), indentation);
                Target::Append(indent, call_parent)
            }
        };
        Some(ClassEdit {
            stripped,
            initialized,
            target,
        })
    }
}

fn is_collection_typed(type_node: &Node<'_>) -> bool {
    match type_node {
        Node::Nullable(nullable) => nullable.expr.as_ref().is_some_and(is_collection_typed),
        Node::Union(union) => union.types.iter().flatten().any(is_collection_typed),
        Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_) => {
            resolved_name(type_node).is_some_and(|name| {
                name.strip_prefix('\\')
                    .unwrap_or(name)
                    .eq_ignore_ascii_case(COLLECTION_CLASS)
            })
        }
        _ => false,
    }
}

/// Whether the constructor holds any `$this->name = ...`.
fn assigns_property(constructor: &Node<'_>, name: &str) -> bool {
    let Node::StmtClassMethod(method) = constructor else {
        return false;
    };
    let Some(body) = method.stmt.as_ref() else {
        return false;
    };
    let mut found = false;
    inspect(body, &mut |node| {
        if let Node::ExprAssign(assign) = node
            && let Some(Node::ExprPropertyFetch(fetch)) = assign.var.as_ref()
            && is_this(fetch.var.as_ref())
            && identifier_name(fetch.prop.as_ref()) == Some(name)
        {
            found = true;
        }
        !found
    });
    found
}

fn assign_code(names: &[String], indent: &str) -> String {
    names
        .iter()
        .map(|name| format!("\n{indent}$this->{name} = new \\{ARRAY_COLLECTION_CLASS}();"))
        .collect()
}

impl Rule for InitializeCollectionInConstructor {
    fn name(&self) -> &'static str {
        "doctrine-initialize-collection-in-constructor"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut edits: HashMap<usize, ClassEdit> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            let imports = docclass::collect(tree);
            each_class(tree, &mut |class_node, class| {
                if let Some(edit) = self.class_edit(class_node, class, &resolver, &imports) {
                    edits.insert(std::ptr::from_ref(class) as usize, edit);
                }
            });
        }
        if edits.is_empty() {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            let Some(edit) = edits.remove(&(std::ptr::from_ref(&**class) as usize)) else {
                return true;
            };
            for statement in class.stmts.iter_mut().flatten() {
                let Node::StmtPropertyList(list) = statement else {
                    continue;
                };
                for property in list.props.iter_mut().flatten() {
                    if let Node::StmtProperty(property) = property
                        && edit.stripped.contains(&(std::ptr::from_ref(&**property) as usize))
                    {
                        changed |= property.equal_tkn.is_some() || property.expr.is_some();
                        property.equal_tkn = None;
                        property.expr = None;
                    }
                }
            }
            if edit.initialized.is_empty() {
                return true;
            }
            match edit.target {
                Target::Prepend(indent) => {
                    let code = format!(
                        "public function __construct() {{{}}}",
                        assign_code(&edit.initialized, &indent)
                    );
                    let Some(mut members) = parse_members(arena, &code) else {
                        return true;
                    };
                    let Some(Node::StmtClassMethod(parsed)) = members.first_mut() else {
                        return true;
                    };
                    let Some(Node::StmtStmtList(parsed_body)) = parsed.stmt.as_mut() else {
                        return true;
                    };
                    let Some(mut assigns) = parsed_body.stmts.take() else {
                        return true;
                    };
                    let constructor = class.stmts.iter_mut().flatten().find_map(|statement| match statement {
                        Node::StmtClassMethod(method)
                            if identifier_name(method.name.as_ref())
                                .is_some_and(|name| name.eq_ignore_ascii_case("__construct")) =>
                        {
                            Some(method)
                        }
                        _ => None,
                    });
                    if let Some(constructor) = constructor
                        && let Some(Node::StmtStmtList(body)) = constructor.stmt.as_mut()
                    {
                        assigns.extend(body.stmts.take().into_iter().flatten());
                        body.stmts = Some(assigns);
                        changed = true;
                    }
                }
                Target::Append(indent, call_parent) => {
                    let mut code = String::new();
                    if call_parent {
                        code = format!("\n{indent}{indent}parent::__construct();");
                    }
                    code += &assign_code(&edit.initialized, &format!("{indent}{indent}"));
                    let Some(members) = parse_members(
                        arena,
                        &format!("\n{indent}public function __construct()\n{indent}{{{code}\n{indent}}}"),
                    ) else {
                        return true;
                    };
                    match class.stmts.as_mut() {
                        Some(statements) => statements.extend(members),
                        None => class.stmts = Some(members),
                    }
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
    use super::*;
    use rustor_base::testing::{assert_rule, with_root};

    fn check(source: &str, expected: &str) {
        let mut registry = Registry::new();
        with_root(source, |_, root| registry.collect(root));
        assert_rule(
            &InitializeCollectionInConstructor::with_registry(Arc::new(registry)),
            source,
            expected,
        );
    }

    #[test]
    fn creates_a_constructor_for_a_to_many_attribute_property() {
        check(
            r#"<?php
use Doctrine\ORM\Mapping\Entity;
use Doctrine\ORM\Mapping\OneToMany;
#[Entity]
class SomeClass
{
    #[OneToMany(targetEntity: 'SomeClass')]
    private $items = [];
}"#,
            r#"<?php
use Doctrine\ORM\Mapping\Entity;
use Doctrine\ORM\Mapping\OneToMany;
#[Entity]
class SomeClass
{
    #[OneToMany(targetEntity: 'SomeClass')]
    private $items;
    public function __construct()
    {
        $this->items = new \Doctrine\Common\Collections\ArrayCollection();
    }
}"#,
        );
    }

    #[test]
    fn initializes_a_collection_typed_property_of_an_annotated_document() {
        check(
            r#"<?php
use Doctrine\Common\Collections\Collection;
use Doctrine\ODM\MongoDB\Mapping\Annotations as MongoDB;
/**
 * @MongoDB\Document()
 */
final class Document
{
    protected ?Collection $items;

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
use Doctrine\ODM\MongoDB\Mapping\Annotations as MongoDB;
/**
 * @MongoDB\Document()
 */
final class Document
{
    protected ?Collection $items;

    public function __construct(string $name)
    {
        $this->items = new \Doctrine\Common\Collections\ArrayCollection();
        $this->name = $name;
    }
}"#,
        );
    }

    #[test]
    fn skips_an_abstract_class() {
        check(
            r#"<?php
use Doctrine\ORM\Mapping\Entity;
use Doctrine\ORM\Mapping\OneToMany;
#[Entity]
abstract class SkipAbstract
{
    #[OneToMany(targetEntity: 'SomeClass')]
    private $items = [];
}"#,
            r#"<?php
use Doctrine\ORM\Mapping\Entity;
use Doctrine\ORM\Mapping\OneToMany;
#[Entity]
abstract class SkipAbstract
{
    #[OneToMany(targetEntity: 'SomeClass')]
    private $items = [];
}"#,
        );
    }

    #[test]
    fn skips_a_property_the_constructor_assigns() {
        check(
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\ORM\Mapping\Entity;
use Doctrine\ORM\Mapping\OneToMany;
#[Entity]
class SkipAssigned
{
    #[OneToMany(targetEntity: 'SomeClass')]
    private $items;

    public function __construct()
    {
        $this->items = new ArrayCollection();
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\ORM\Mapping\Entity;
use Doctrine\ORM\Mapping\OneToMany;
#[Entity]
class SkipAssigned
{
    #[OneToMany(targetEntity: 'SomeClass')]
    private $items;

    public function __construct()
    {
        $this->items = new ArrayCollection();
    }
}"#,
        );
    }

    #[test]
    fn skips_a_class_with_an_unknown_parent() {
        check(
            r#"<?php
use Doctrine\ORM\Mapping\Entity;
use Doctrine\ORM\Mapping\OneToMany;
#[Entity]
class Child extends UnknownParent
{
    #[OneToMany(targetEntity: 'SomeClass')]
    private $items;
}"#,
            r#"<?php
use Doctrine\ORM\Mapping\Entity;
use Doctrine\ORM\Mapping\OneToMany;
#[Entity]
class Child extends UnknownParent
{
    #[OneToMany(targetEntity: 'SomeClass')]
    private $items;
}"#,
        );
    }
}
