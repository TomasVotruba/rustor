//! Documents a getter of a Doctrine to-many property as returning a generic
//! Collection - port of Rector's CompleteReturnDocblockFromToManyRector. A
//! method of an entity-like class whose sole return is `$this->trainings`,
//! mapped `@ORM\OneToMany(targetEntity=Training::class)`, gets `@return
//! \Doctrine\Common\Collections\Collection<int, \App\Training>`.
//!
//! An `indexBy` mapping keys the collection by int or string, as the target
//! class maps the field as an integer column or as a string, ascii_string, guid
//! or text one; a column of no type on a native `string` property is a string
//! one. Unlike Rector it leaves a field of another or unknown column type. A
//! target class it cannot find is written as the annotation spells it, as
//! Rector does.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Node, StmtClassMethod};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::arraydoc;
use rustor_base::rule::internal::docblock::{method_leading_token, method_leading_token_mut};
use rustor_base::rule::internal::docclass::{self, Imports};
use rustor_base::rule::internal::doctrine::{
    ColumnCollector, Mapping, doc_comment, find_property, is_entity_like, keyed_generic_collection, split_type,
    tag_type, unwrap_parentheses,
};
use rustor_base::rule::internal::localcallee::{each_class, is_this};
use rustor_base::rule::internal::methodreturn::collect_returns;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect_mut;

/// Take a key and a value type; PHPStan reads any other number of generic
/// arguments on them as no generic type.
const COLLECTION_CLASSES: [&str; 3] = [
    "doctrine\\common\\collections\\collection",
    "doctrine\\common\\collections\\arraycollection",
    "doctrine\\common\\collections\\readablecollection",
];

/// The generic docblock types that are no object.
const PSEUDO_TYPES: [&str; 15] = [
    "array",
    "list",
    "non-empty-array",
    "non-empty-list",
    "iterable",
    "class-string",
    "interface-string",
    "trait-string",
    "enum-string",
    "key-of",
    "value-of",
    "int-mask",
    "int-mask-of",
    "int",
    "object",
];

/// Documents to-many getters as returning generic collections.
#[derive(Default)]
pub struct CompleteReturnDocblockFromToMany {
    class_registry: Option<Arc<Registry>>,
    columns: Option<Arc<ColumnCollector>>,
}

impl CompleteReturnDocblockFromToMany {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves target classes declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        CompleteReturnDocblockFromToMany {
            class_registry: Some(class_registry),
            columns: None,
        }
    }

    /// Also reads the Column types of target classes, for an `indexBy` field.
    pub fn with_columns(class_registry: Option<Arc<Registry>>, columns: Arc<ColumnCollector>) -> Self {
        CompleteReturnDocblockFromToMany {
            class_registry,
            columns: Some(columns),
        }
    }

    /// The `@return` type a getter of a to-many property should document.
    fn return_type(&self, class_node: &Node<'_>, method: &StmtClassMethod<'_>, mapping: &Mapping) -> Option<String> {
        let list_node = returned_property(class_node, method)?;
        let Node::StmtPropertyList(list) = list_node else {
            return None;
        };
        let registry = self.class_registry.as_deref();
        let target = mapping
            .to_many_annotation_target(doc_comment(list_node), registry)
            .or_else(|| mapping.to_many_attribute_target(list.attr_groups.as_deref(), registry))?;
        let key_type = mapping.index_key_type(list_node, self.columns.as_deref(), &target)?;
        if is_generic_object(&tag_type(method_leading_token(method), "@return", ""), &mapping.imports) {
            return None;
        }
        Some(keyed_generic_collection(key_type, &target))
    }
}

/// The property list a method's sole return reads as `$this->property`.
fn returned_property<'t, 'a>(class_node: &'t Node<'a>, method: &StmtClassMethod<'_>) -> Option<&'t Node<'a>> {
    let returns = collect_returns(method.stmt.as_ref()?);
    let [only] = returns.as_slice() else {
        return None;
    };
    let Some(Node::ExprPropertyFetch(fetch)) = only.expr.as_ref() else {
        return None;
    };
    if !is_this(fetch.var.as_ref()) {
        return None;
    }
    let name = identifier_name(fetch.prop.as_ref())?;
    let (list_node, list) = find_property(Some(class_node), name)?.list?;
    list.props
        .as_ref()
        .is_some_and(|props| props.len() == 1)
        .then_some(list_node)
}

/// Whether a `@return` type is one PHPStan reads as a generic object, such as
/// `Collection<int, Training>`: a single class with generic arguments, not a
/// union, an array or another pseudo type.
fn is_generic_object(type_text: &str, imports: &Imports) -> bool {
    let type_text = unwrap_parentheses(type_text);
    if split_type(type_text, b'|').len() > 1 || split_type(type_text, b'&').len() > 1 {
        return false;
    }
    let Some((name, arguments)) = type_text.split_once('<') else {
        return false;
    };
    let Some(arguments) = arguments.strip_suffix('>') else {
        return false;
    };
    let Some(resolved) = imports.resolve(name.trim()) else {
        return false;
    };
    if !name.contains('\\') && PSEUDO_TYPES.contains(&name.trim().to_lowercase().as_str()) {
        return false;
    }
    if COLLECTION_CLASSES.contains(&resolved.to_lowercase().as_str()) {
        return split_type(arguments, b',').len() == 2;
    }
    true
}

impl Rule for CompleteReturnDocblockFromToMany {
    fn name(&self) -> &'static str {
        "doctrine-complete-return-docblock-from-to-many"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["tomany", "referencemany", "embedmany"]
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
                    let Node::StmtClassMethod(method) = statement else {
                        continue;
                    };
                    if method.stmt.is_none()
                        || identifier_name(method.name.as_ref()).is_none_or(|name| name.starts_with("__"))
                    {
                        continue;
                    }
                    if let Some(type_text) = self.return_type(class_node, method, &mapping) {
                        types.insert(std::ptr::from_ref(&**method) as usize, type_text);
                    }
                }
            });
        }
        if types.is_empty() {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClassMethod(method) = node
                && let Some(type_text) = types.get(&(std::ptr::from_ref(&**method) as usize))
            {
                changed |= arraydoc::set_tag_type(
                    context.arena,
                    method_leading_token_mut(method),
                    "@return",
                    "",
                    type_text,
                );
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
        assert_rule(&CompleteReturnDocblockFromToMany::new(), source, expected);
    }

    #[test]
    fn keys_an_indexby_guid_or_untyped_string_column_by_string() {
        let target = "<?php\nnamespace App\\Entity;\nuse Doctrine\\ORM\\Mapping as ORM;\nclass Training\n{\n    #[ORM\\Column(type: 'guid')]\n    private string $code;\n    #[ORM\\Column]\n    private string $slug;\n}";
        let mut columns = ColumnCollector::new();
        with_root(target, |_, root| columns.collect(root));
        let rule = CompleteReturnDocblockFromToMany::with_columns(None, Arc::new(columns));
        assert_rule(
            &rule,
            r#"<?php
namespace App;
use Doctrine\ORM\Mapping as ORM;
use App\Entity\Training;
#[ORM\Entity]
class Trainer
{
    #[ORM\OneToMany(targetEntity: Training::class, indexBy: 'code')]
    private $trainings;
    #[ORM\OneToMany(targetEntity: Training::class, indexBy: 'slug')]
    private $slugTrainings;
    public function getTrainings()
    {
        return $this->trainings;
    }
    public function getSlugTrainings()
    {
        return $this->slugTrainings;
    }
}"#,
            r#"<?php
namespace App;
use Doctrine\ORM\Mapping as ORM;
use App\Entity\Training;
#[ORM\Entity]
class Trainer
{
    #[ORM\OneToMany(targetEntity: Training::class, indexBy: 'code')]
    private $trainings;
    #[ORM\OneToMany(targetEntity: Training::class, indexBy: 'slug')]
    private $slugTrainings;
    /**
     * @return \Doctrine\Common\Collections\Collection<string, \App\Entity\Training>
     */
    public function getTrainings()
    {
        return $this->trainings;
    }
    /**
     * @return \Doctrine\Common\Collections\Collection<string, \App\Entity\Training>
     */
    public function getSlugTrainings()
    {
        return $this->slugTrainings;
    }
}"#,
        );
    }

    #[test]
    fn documents_a_getter() {
        check(
            r#"<?php
namespace App;
use Doctrine\ORM\Mapping as ORM;
use Doctrine\Common\Collections\Collection;
use App\Entity\Training;
/**
 * @ORM\Entity
 */
final class Trainer
{
    /**
     * @ORM\OneToMany(targetEntity=Training::class, mappedBy="trainer")
     */
    private $trainings;

    public function getTrainings(): Collection
    {
        return $this->trainings;
    }
}"#,
            r#"<?php
namespace App;
use Doctrine\ORM\Mapping as ORM;
use Doctrine\Common\Collections\Collection;
use App\Entity\Training;
/**
 * @ORM\Entity
 */
final class Trainer
{
    /**
     * @ORM\OneToMany(targetEntity=Training::class, mappedBy="trainer")
     */
    private $trainings;

    /**
     * @return \Doctrine\Common\Collections\Collection<int, \App\Entity\Training>
     */
    public function getTrainings(): Collection
    {
        return $this->trainings;
    }
}"#,
        );
    }

    #[test]
    fn replaces_a_plain_return() {
        check(
            r#"<?php
namespace App;
use Doctrine\ORM\Mapping as ORM;
use Doctrine\Common\Collections\Collection;
use App\Entity\Training;
/**
 * @ORM\Entity
 */
final class Trainer
{
    /**
     * @ORM\OneToMany(targetEntity=Training::class, mappedBy="trainer")
     */
    private $trainings;

    /**
     * @return Collection
     */
    public function getTrainings()
    {
        return $this->trainings;
    }
}"#,
            r#"<?php
namespace App;
use Doctrine\ORM\Mapping as ORM;
use Doctrine\Common\Collections\Collection;
use App\Entity\Training;
/**
 * @ORM\Entity
 */
final class Trainer
{
    /**
     * @ORM\OneToMany(targetEntity=Training::class, mappedBy="trainer")
     */
    private $trainings;

    /**
     * @return \Doctrine\Common\Collections\Collection<int, \App\Entity\Training>
     */
    public function getTrainings()
    {
        return $this->trainings;
    }
}"#,
        );
    }

    #[test]
    fn skips_a_generic_return() {
        check(
            r#"<?php
namespace App;
use Doctrine\ORM\Mapping as ORM;
use Doctrine\Common\Collections\Collection;
use App\Entity\Training;
/**
 * @ORM\Entity
 */
final class Trainer
{
    /**
     * @ORM\OneToMany(targetEntity=Training::class, mappedBy="trainer")
     */
    private $trainings;

    /**
     * @return Collection<int, Training>
     */
    public function getTrainings()
    {
        return $this->trainings;
    }
}"#,
            r#"<?php
namespace App;
use Doctrine\ORM\Mapping as ORM;
use Doctrine\Common\Collections\Collection;
use App\Entity\Training;
/**
 * @ORM\Entity
 */
final class Trainer
{
    /**
     * @ORM\OneToMany(targetEntity=Training::class, mappedBy="trainer")
     */
    private $trainings;

    /**
     * @return Collection<int, Training>
     */
    public function getTrainings()
    {
        return $this->trainings;
    }
}"#,
        );
    }

    #[test]
    fn skips_several_returns() {
        check(
            r#"<?php
namespace App;
use Doctrine\ORM\Mapping as ORM;
use Doctrine\Common\Collections\Collection;
use App\Entity\Training;
/**
 * @ORM\Entity
 */
final class Trainer
{
    /**
     * @ORM\OneToMany(targetEntity=Training::class, mappedBy="trainer")
     */
    private $trainings;

    public function getTrainings(): Collection
    {
        if (rand(0, 1)) {
            return $this->trainings;
        }
        return $this->other;
    }
}"#,
            r#"<?php
namespace App;
use Doctrine\ORM\Mapping as ORM;
use Doctrine\Common\Collections\Collection;
use App\Entity\Training;
/**
 * @ORM\Entity
 */
final class Trainer
{
    /**
     * @ORM\OneToMany(targetEntity=Training::class, mappedBy="trainer")
     */
    private $trainings;

    public function getTrainings(): Collection
    {
        if (rand(0, 1)) {
            return $this->trainings;
        }
        return $this->other;
    }
}"#,
        );
    }
}
