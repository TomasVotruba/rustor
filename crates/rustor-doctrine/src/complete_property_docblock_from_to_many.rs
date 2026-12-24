//! Documents a Doctrine to-many property as a generic Collection - port of
//! Rector's CompletePropertyDocblockFromToManyRector. A property of an
//! entity-like class mapped `@ORM\OneToMany(targetEntity=Training::class)` gets
//! `@var \Doctrine\Common\Collections\Collection<int, \App\Training>`,
//! replacing a `Collection|Training[]` or `Training[]` @var.
//!
//! An `indexBy` mapping keys the collection by int or string, as the target
//! class maps the field as an integer column or as a string, ascii_string, guid
//! or text one; a column of no type on a native `string` property is a string
//! one. Unlike Rector it leaves a field of another or unknown column type, and
//! a target class it cannot find.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::Node;
use php_parser::visitor::leading::leading_token_mut;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::arraydoc;
use rustor_base::rule::internal::docclass;
use rustor_base::rule::internal::doctrine::{
    ColumnCollector, Mapping, TO_MANY_CLASSES, doc_comment, has_mapping_annotation, is_entity_like,
    keyed_generic_collection, var_tag_type,
};
use rustor_base::rule::internal::localcallee::each_class;
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token};

/// Documents to-many properties as generic collections.
#[derive(Default)]
pub struct CompletePropertyDocblockFromToMany {
    class_registry: Option<Arc<Registry>>,
    columns: Option<Arc<ColumnCollector>>,
}

impl CompletePropertyDocblockFromToMany {
    pub fn new() -> Self {
        Self::default()
    }

    /// Also reads the Column types of target classes, for an `indexBy` field.
    pub fn with_columns(class_registry: Option<Arc<Registry>>, columns: Arc<ColumnCollector>) -> Self {
        CompletePropertyDocblockFromToMany {
            class_registry,
            columns: Some(columns),
        }
    }

    /// The `@var` type a to-many property list should document.
    fn var_type(&self, list_node: &Node<'_>, mapping: &Mapping) -> Option<String> {
        let Node::StmtPropertyList(list) = list_node else {
            return None;
        };
        let registry = self.class_registry.as_deref();
        let var_type = var_tag_type(leading_token(list_node));
        let target = if has_mapping_annotation(doc_comment(list_node), &mapping.imports, &TO_MANY_CLASSES) {
            if var_type.is_empty() {
                mapping.to_many_annotation_target(doc_comment(list_node), registry)
            } else {
                mapping.array_item_class(&var_type, registry)
            }
        } else {
            mapping.to_many_attribute_target(list.attr_groups.as_deref(), registry)
        }?;
        let key_type = mapping.index_key_type(list_node, self.columns.as_deref(), &target)?;
        if mapping.is_generic_collection(&var_type, key_type, &target) {
            return None;
        }
        Some(keyed_generic_collection(key_type, &target))
    }
}

impl Rule for CompletePropertyDocblockFromToMany {
    fn name(&self) -> &'static str {
        "doctrine-complete-property-docblock-from-to-many"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut types: HashMap<usize, String> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let mapping = Mapping {
                imports: docclass::collect(tree),
            };
            each_class(tree, &mut |class_node, class| {
                if !is_entity_like(class_node, class, &mapping.imports) {
                    return;
                }
                for statement in class.stmts.iter().flatten() {
                    if let Node::StmtPropertyList(list) = statement
                        && list.props.as_ref().is_some_and(|props| props.len() == 1)
                        && let Some(type_text) = self.var_type(statement, &mapping)
                    {
                        types.insert(std::ptr::from_ref(&**list) as usize, type_text);
                    }
                }
            });
        }
        if types.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            let Node::StmtPropertyList(list) = node else {
                return true;
            };
            if let Some(type_text) = types.get(&(std::ptr::from_ref(&**list) as usize)) {
                arraydoc::set_tag_type(context.arena, leading_token_mut(node), "@var", "", type_text);
            }
            true
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{assert_rule, with_root};

    /// Stands in for the target entity, declared in another file.
    const TRAINING: &str = "<?php\nnamespace App\\Entity;\nuse Doctrine\\ORM\\Mapping as ORM;\nclass Training\n{\n    #[ORM\\Column(type: 'integer')]\n    private int $id;\n    #[ORM\\Column(type: 'string')]\n    private string $name;\n    /**\n     * @ORM\\Column(name=\"uuid\", type=\"guid\")\n     */\n    private string $uuid;\n    #[ORM\\Column]\n    private string $slug;\n    #[ORM\\Column]\n    private ?string $note;\n}";

    fn check(source: &str, expected: &str) {
        let mut columns = ColumnCollector::new();
        with_root(TRAINING, |_, root| columns.collect(root));
        let rule = CompletePropertyDocblockFromToMany::with_columns(None, Arc::new(columns));
        assert_rule(&rule, source, expected);
    }

    #[test]
    fn replaces_an_array_var() {
        check(
            r#"<?php
namespace App;
use Doctrine\ORM\Mapping as ORM;
use Doctrine\Common\Collections\Collection;
use App\Entity\Training;
/**
 * @ORM\Entity
 */
class Trainer
{
    /**
     * @ORM\OneToMany(targetEntity=Training::class, mappedBy="trainer")
     * @var Collection|Training[]
     */
    private $trainings = [];
}"#,
            r#"<?php
namespace App;
use Doctrine\ORM\Mapping as ORM;
use Doctrine\Common\Collections\Collection;
use App\Entity\Training;
/**
 * @ORM\Entity
 */
class Trainer
{
    /**
     * @ORM\OneToMany(targetEntity=Training::class, mappedBy="trainer")
     * @var \Doctrine\Common\Collections\Collection<int, \App\Entity\Training>
     */
    private $trainings = [];
}"#,
        );
    }

    #[test]
    fn adds_var_from_the_annotation_target() {
        check(
            r#"<?php
namespace App;
use Doctrine\ORM\Mapping as ORM;
use Doctrine\Common\Collections\Collection;
use App\Entity\Training;
/**
 * @ORM\Entity
 */
class Trainer
{
    /**
     * @ORM\ManyToMany(targetEntity=Training::class, mappedBy="trainer")
     */
    private $trainings = [];
}"#,
            r#"<?php
namespace App;
use Doctrine\ORM\Mapping as ORM;
use Doctrine\Common\Collections\Collection;
use App\Entity\Training;
/**
 * @ORM\Entity
 */
class Trainer
{
    /**
     * @ORM\ManyToMany(targetEntity=Training::class, mappedBy="trainer")
     * @var \Doctrine\Common\Collections\Collection<int, \App\Entity\Training>
     */
    private $trainings = [];
}"#,
        );
    }

    #[test]
    fn writes_a_docblock_for_an_attribute_mapping() {
        check(
            r#"<?php
namespace App;
use Doctrine\ORM\Mapping as ORM;
use Doctrine\Common\Collections\Collection;
use App\Entity\Training;
#[ORM\Entity]
class Trainer
{
    #[ORM\ManyToMany(targetEntity: Training::class, mappedBy: 'trainer')]
    private $practices = [];
}"#,
            r#"<?php
namespace App;
use Doctrine\ORM\Mapping as ORM;
use Doctrine\Common\Collections\Collection;
use App\Entity\Training;
#[ORM\Entity]
class Trainer
{
    /**
     * @var \Doctrine\Common\Collections\Collection<int, \App\Entity\Training>
     */
    #[ORM\ManyToMany(targetEntity: Training::class, mappedBy: 'trainer')]
    private $practices = [];
}"#,
        );
    }

    #[test]
    fn skips_a_generic_collection_var() {
        check(
            r#"<?php
namespace App;
use Doctrine\ORM\Mapping as ORM;
use Doctrine\Common\Collections\Collection;
use App\Entity\Training;
#[ORM\Entity]
class Trainer
{
    /**
     * @var Collection<int, Training>
     */
    #[ORM\OneToMany(mappedBy: 'trainer', targetEntity: Training::class)]
    private Collection $trainings;
}"#,
            r#"<?php
namespace App;
use Doctrine\ORM\Mapping as ORM;
use Doctrine\Common\Collections\Collection;
use App\Entity\Training;
#[ORM\Entity]
class Trainer
{
    /**
     * @var Collection<int, Training>
     */
    #[ORM\OneToMany(mappedBy: 'trainer', targetEntity: Training::class)]
    private Collection $trainings;
}"#,
        );
    }

    #[test]
    fn keys_an_indexby_string_column_by_string() {
        check(
            r#"<?php
namespace App;
use Doctrine\ORM\Mapping as ORM;
use Doctrine\Common\Collections\Collection;
use App\Entity\Training;
/**
 * @ORM\Entity
 */
class Trainer
{
    /**
     * @ORM\OneToMany(targetEntity=Training::class, indexBy="name")
     * @var Training[]
     */
    private $trainings = [];
}"#,
            r#"<?php
namespace App;
use Doctrine\ORM\Mapping as ORM;
use Doctrine\Common\Collections\Collection;
use App\Entity\Training;
/**
 * @ORM\Entity
 */
class Trainer
{
    /**
     * @ORM\OneToMany(targetEntity=Training::class, indexBy="name")
     * @var \Doctrine\Common\Collections\Collection<string, \App\Entity\Training>
     */
    private $trainings = [];
}"#,
        );
    }

    #[test]
    fn keys_an_indexby_guid_column_by_string() {
        check(
            r#"<?php
namespace App;
use Doctrine\ORM\Mapping as ORM;
use Doctrine\Common\Collections\Collection;
use App\Entity\Training;
#[ORM\Entity]
class Trainer
{
    /**
     * @var Training[]
     */
    #[ORM\OneToMany(targetEntity: Training::class, indexBy: 'uuid')]
    private $trainings = [];
}"#,
            r#"<?php
namespace App;
use Doctrine\ORM\Mapping as ORM;
use Doctrine\Common\Collections\Collection;
use App\Entity\Training;
#[ORM\Entity]
class Trainer
{
    /**
     * @var \Doctrine\Common\Collections\Collection<string, \App\Entity\Training>
     */
    #[ORM\OneToMany(targetEntity: Training::class, indexBy: 'uuid')]
    private $trainings = [];
}"#,
        );
    }

    #[test]
    fn keys_an_indexby_untyped_column_on_a_string_property_by_string() {
        check(
            r#"<?php
namespace App;
use Doctrine\ORM\Mapping as ORM;
use Doctrine\Common\Collections\Collection;
use App\Entity\Training;
#[ORM\Entity]
class Trainer
{
    /**
     * @var Training[]
     */
    #[ORM\OneToMany(targetEntity: Training::class, indexBy: 'slug')]
    private $trainings = [];
}"#,
            r#"<?php
namespace App;
use Doctrine\ORM\Mapping as ORM;
use Doctrine\Common\Collections\Collection;
use App\Entity\Training;
#[ORM\Entity]
class Trainer
{
    /**
     * @var \Doctrine\Common\Collections\Collection<string, \App\Entity\Training>
     */
    #[ORM\OneToMany(targetEntity: Training::class, indexBy: 'slug')]
    private $trainings = [];
}"#,
        );
    }

    #[test]
    fn skips_an_indexby_untyped_column_on_a_nullable_string_property() {
        check(
            r#"<?php
namespace App;
use Doctrine\ORM\Mapping as ORM;
use Doctrine\Common\Collections\Collection;
use App\Entity\Training;
#[ORM\Entity]
class Trainer
{
    /**
     * @var Training[]
     */
    #[ORM\OneToMany(targetEntity: Training::class, indexBy: 'note')]
    private $trainings = [];
}"#,
            r#"<?php
namespace App;
use Doctrine\ORM\Mapping as ORM;
use Doctrine\Common\Collections\Collection;
use App\Entity\Training;
#[ORM\Entity]
class Trainer
{
    /**
     * @var Training[]
     */
    #[ORM\OneToMany(targetEntity: Training::class, indexBy: 'note')]
    private $trainings = [];
}"#,
        );
    }

    #[test]
    fn skips_an_indexby_field_with_no_known_column() {
        check(
            r#"<?php
namespace App;
use Doctrine\ORM\Mapping as ORM;
use Doctrine\Common\Collections\Collection;
use App\Entity\Training;
/**
 * @ORM\Entity
 */
class Trainer
{
    /**
     * @ORM\OneToMany(targetEntity=Training::class, indexBy="missing")
     * @var Training[]
     */
    private $trainings = [];
}"#,
            r#"<?php
namespace App;
use Doctrine\ORM\Mapping as ORM;
use Doctrine\Common\Collections\Collection;
use App\Entity\Training;
/**
 * @ORM\Entity
 */
class Trainer
{
    /**
     * @ORM\OneToMany(targetEntity=Training::class, indexBy="missing")
     * @var Training[]
     */
    private $trainings = [];
}"#,
        );
    }

    #[test]
    fn keys_an_indexby_integer_column_by_int() {
        check(
            r#"<?php
namespace App;
use Doctrine\ORM\Mapping as ORM;
use Doctrine\Common\Collections\Collection;
use App\Entity\Training;
/**
 * @ORM\Entity
 */
class Trainer
{
    /**
     * @var Training[]
     */
    #[ORM\OneToMany(targetEntity: Training::class, indexBy: 'id')]
    private $trainings = [];
}"#,
            r#"<?php
namespace App;
use Doctrine\ORM\Mapping as ORM;
use Doctrine\Common\Collections\Collection;
use App\Entity\Training;
/**
 * @ORM\Entity
 */
class Trainer
{
    /**
     * @var \Doctrine\Common\Collections\Collection<int, \App\Entity\Training>
     */
    #[ORM\OneToMany(targetEntity: Training::class, indexBy: 'id')]
    private $trainings = [];
}"#,
        );
    }

    #[test]
    fn skips_a_class_that_is_not_an_entity() {
        check(
            r#"<?php
namespace App;
use Doctrine\ORM\Mapping as ORM;
use Doctrine\Common\Collections\Collection;
use App\Entity\Training;
class Trainer
{
    /**
     * @ORM\OneToMany(targetEntity=Training::class)
     */
    private $trainings = [];
}"#,
            r#"<?php
namespace App;
use Doctrine\ORM\Mapping as ORM;
use Doctrine\Common\Collections\Collection;
use App\Entity\Training;
class Trainer
{
    /**
     * @ORM\OneToMany(targetEntity=Training::class)
     */
    private $trainings = [];
}"#,
        );
    }
}
