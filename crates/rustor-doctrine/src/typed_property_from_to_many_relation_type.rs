//! Types a private to-many relation property as `\Doctrine\Common\Collections\Collection`, dropping its default, a
//! port of Rector's TypedPropertyFromToManyRelationTypeRector. Requires PHP 7.4+.

use std::collections::HashSet;

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docclass;
use rustor_base::rule::internal::doctrine::{
    COLLECTION_CLASS, can_type_as_collection, is_name, is_to_many, node_address, remove_default, set_collection_type,
};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};

/// Adds the Collection type to to-many relation properties.
#[derive(Default)]
pub struct TypedPropertyFromToManyRelationType {
    php_version: Option<Version>,
}

impl TypedPropertyFromToManyRelationType {
    pub fn with_version(php_version: Option<Version>) -> Self {
        TypedPropertyFromToManyRelationType { php_version }
    }
}

impl Rule for TypedPropertyFromToManyRelationType {
    fn name(&self) -> &'static str {
        "doctrine-typed-property-from-to-many-relation-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 4)))
        {
            return false;
        }
        let arena = context.arena;
        let mut typed = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let imports = docclass::collect(tree);
            inspect(tree, &mut |node| {
                let Node::StmtClass(class) = node else {
                    return true;
                };
                for statement in class.stmts.iter().flatten() {
                    let Node::StmtPropertyList(list) = statement else {
                        continue;
                    };
                    if list.hooks.is_some()
                        || (matches!(
                            list.r#type,
                            Some(Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_))
                        ) && is_name(list.r#type.as_ref(), COLLECTION_CLASS))
                    {
                        continue;
                    }
                    if is_to_many(statement, list, &imports) && can_type_as_collection(class, list) {
                        typed.insert(node_address(statement));
                    }
                }
                true
            });
        }
        if typed.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            let address = node_address(node);
            if let Node::StmtPropertyList(list) = node
                && typed.contains(&address)
            {
                remove_default(list);
                set_collection_type(arena, list);
            }
            true
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::TypedPropertyFromToManyRelationType;
    use rustor_base::testing::assert_rule;

    fn assert_applies(source: &str, expected: &str) {
        assert_rule(
            &TypedPropertyFromToManyRelationType::with_version(Some(Version::new(8, 1))),
            source,
            expected,
        );
    }

    #[test]
    fn types_annotated_and_attributed_relations() {
        assert_applies(
            r#"<?php
namespace App;

use Doctrine\ORM\Mapping as ORM;
use Doctrine\Common\Collections\ArrayCollection;

class DoctrineRelationToMany
{
    /**
     * @ORM\ManyToMany(targetEntity="App\Car")
     */
    private $cars = null;

    #[ORM\OneToMany(targetEntity: "App\Product")]
    private $items;

    public function __construct()
    {
        $this->cars = new ArrayCollection();
    }
}
"#,
            r#"<?php
namespace App;

use Doctrine\ORM\Mapping as ORM;
use Doctrine\Common\Collections\ArrayCollection;

class DoctrineRelationToMany
{
    /**
     * @ORM\ManyToMany(targetEntity="App\Car")
     */
    private \Doctrine\Common\Collections\Collection $cars;

    #[ORM\OneToMany(targetEntity: "App\Product")]
    private \Doctrine\Common\Collections\Collection $items;

    public function __construct()
    {
        $this->cars = new ArrayCollection();
    }
}
"#,
        );
    }

    #[test]
    fn replaces_an_array_and_a_nullable_type() {
        assert_applies(
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class OdmEmbedMany
{
    /**
     * @\Doctrine\ODM\MongoDB\Mapping\Annotations\EmbedMany()
     */
    private ?Collection $terms = null;

    /**
     * @\Doctrine\ODM\MongoDB\Mapping\Annotations\ReferenceMany(targetDocument="Term")
     */
    private array $products;
}
"#,
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class OdmEmbedMany
{
    /**
     * @\Doctrine\ODM\MongoDB\Mapping\Annotations\EmbedMany()
     */
    private \Doctrine\Common\Collections\Collection $terms;

    /**
     * @\Doctrine\ODM\MongoDB\Mapping\Annotations\ReferenceMany(targetDocument="Term")
     */
    private \Doctrine\Common\Collections\Collection $products;
}
"#,
        );
    }

    #[test]
    fn keeps_unmapped_public_array_assigned_and_target_less_attribute_properties() {
        let source = r#"<?php
namespace App;

use Doctrine\ORM\Mapping as ORM;

class SkipProperties
{
    public $training;

    /**
     * @ORM\OneToMany(targetEntity="App\Car")
     */
    public $cars;

    /**
     * @ORM\OneToMany(targetEntity="App\Car")
     */
    private $others;

    #[ORM\OneToMany(mappedBy: "owner")]
    private $items;

    public function reset()
    {
        $this->others = [];
    }
}
"#;
        assert_applies(source, source);
    }
}
