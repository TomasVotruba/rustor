//! Types a property of a Doctrine entity that the constructor fills with `new ArrayCollection()` as a non-nullable
//! Collection and drops its default, a port of Rector's RemoveNullFromInstantiatedArrayCollectionPropertyRector.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Node, StmtClass};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docclass;
use rustor_base::rule::internal::doctrine::{
    ARRAY_COLLECTION_CLASS, COLLECTION_CLASS, is_entity_like, is_name, node_address, remove_default,
};
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, identifier_name};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, leading_token};
use rustor_base::rule::internal::propertyinit::{constructor, variable_name};
use rustor_base::rule::internal::tokens;

/// Types the instantiated Collection properties.
#[derive(Default)]
pub struct RemoveNullFromInstantiatedArrayCollectionProperty;

impl Rule for RemoveNullFromInstantiatedArrayCollectionProperty {
    fn name(&self) -> &'static str {
        "doctrine-remove-null-from-instantiated-array-collection-property"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        // property list address -> whether its type becomes Collection
        let mut changed: HashMap<usize, bool> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let imports = docclass::collect(tree);
            inspect(tree, &mut |node| {
                let Node::StmtClass(class) = node else {
                    return true;
                };
                if !is_entity_like(node, class, &imports) {
                    return true;
                }
                let instantiated = instantiated_properties(class);
                if instantiated.is_empty() {
                    return true;
                }
                for statement in class.stmts.iter().flatten() {
                    let Node::StmtPropertyList(list) = statement else {
                        continue;
                    };
                    let Some(Node::StmtProperty(declared)) = list.props.as_ref().and_then(|props| props.first()) else {
                        continue;
                    };
                    if variable_name(declared.var.as_ref()).is_some_and(|name| instantiated.contains(name)) {
                        changed.insert(
                            node_address(statement),
                            !is_name(list.r#type.as_ref(), COLLECTION_CLASS),
                        );
                    }
                }
                true
            });
        }
        if changed.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            let address = node_address(node);
            let Node::StmtPropertyList(list) = node else {
                return true;
            };
            let Some(retype) = changed.remove(&address) else {
                return true;
            };
            remove_default(list);
            if retype {
                let trivia = match list.r#type.as_ref() {
                    Some(type_node) => leading_token(type_node).and_then(|token| token.free_floating),
                    None => tokens::whitespace(arena, " "),
                };
                list.r#type = Some(fully_qualified_name(arena, COLLECTION_CLASS, trivia));
            }
            true
        });
        true
    }
}

/// The properties a top-level constructor statement assigns a new ArrayCollection.
fn instantiated_properties<'a>(class: &StmtClass<'a>) -> HashSet<&'a str> {
    let mut names = HashSet::new();
    let Some(Node::StmtStmtList(body)) = constructor(class).and_then(|method| method.stmt.as_ref()) else {
        return names;
    };
    for statement in body.stmts.iter().flatten() {
        let Node::StmtExpression(expression) = statement else {
            continue;
        };
        let Some(Node::ExprAssign(assign)) = expression.expr.as_ref() else {
            continue;
        };
        let is_new_array_collection = matches!(assign.expr.as_ref(), Some(Node::ExprNew(new)) if is_name(new.class.as_ref(), ARRAY_COLLECTION_CLASS));
        if !is_new_array_collection {
            continue;
        }
        if let Some(Node::ExprPropertyFetch(fetch)) = assign.var.as_ref()
            && let Some(name) = identifier_name(fetch.prop.as_ref())
        {
            names.insert(name);
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::RemoveNullFromInstantiatedArrayCollectionProperty;
    use rustor_base::testing::assert_rule;

    fn assert_applies(source: &str, expected: &str) {
        assert_rule(&RemoveNullFromInstantiatedArrayCollectionProperty, source, expected);
    }

    #[test]
    fn types_a_nullable_to_many_collection_and_drops_its_default() {
        assert_applies(
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;
use Doctrine\ORM\Mapping as ORM;
#[ORM\Entity]
class SomeClass
{
    #[ORM\OneToMany(targetEntity: Training::class, mappedBy: 'owner')]
    private ?Collection $trainings = null;

    public function __construct()
    {
        $this->trainings = new ArrayCollection();
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;
use Doctrine\ORM\Mapping as ORM;
#[ORM\Entity]
class SomeClass
{
    #[ORM\OneToMany(targetEntity: Training::class, mappedBy: 'owner')]
    private \Doctrine\Common\Collections\Collection $trainings;

    public function __construct()
    {
        $this->trainings = new ArrayCollection();
    }
}"#,
        );
    }

    #[test]
    fn types_an_untyped_to_many_property() {
        assert_applies(
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;
use Doctrine\ORM\Mapping as ORM;
#[ORM\Entity]
class SomeClass
{
    #[ORM\OneToMany(targetEntity: Training::class, mappedBy: 'owner')]
    private $trainings;

    public function __construct()
    {
        $this->trainings = new ArrayCollection();
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;
use Doctrine\ORM\Mapping as ORM;
#[ORM\Entity]
class SomeClass
{
    #[ORM\OneToMany(targetEntity: Training::class, mappedBy: 'owner')]
    private \Doctrine\Common\Collections\Collection $trainings;

    public function __construct()
    {
        $this->trainings = new ArrayCollection();
    }
}"#,
        );
    }

    #[test]
    fn reads_an_annotation_mapping() {
        assert_applies(
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;
use Doctrine\ORM\Mapping as ORM;
/**
 * @ORM\Entity
 */
class SomeClass
{
    /**
     * @ORM\ManyToMany(targetEntity="Training")
     */
    private ?Collection $trainings = null;

    public function __construct()
    {
        $this->trainings = new ArrayCollection();
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;
use Doctrine\ORM\Mapping as ORM;
/**
 * @ORM\Entity
 */
class SomeClass
{
    /**
     * @ORM\ManyToMany(targetEntity="Training")
     */
    private \Doctrine\Common\Collections\Collection $trainings;

    public function __construct()
    {
        $this->trainings = new ArrayCollection();
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_class_that_is_no_entity_alone() {
        let source = r#"<?php
use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;
use Doctrine\ORM\Mapping as ORM;
class SomeClass
{
    #[ORM\OneToMany(targetEntity: Training::class, mappedBy: 'owner')]
    private ?Collection $trainings = null;

    public function __construct()
    {
        $this->trainings = new ArrayCollection();
    }
}"#;
        assert_applies(source, source);
    }
}
