//! Documents the parameter of a Doctrine to-many setter with the property's generic Collection type: a setter of an
//! entity-like class assigning its untyped `$trainings` to a to-many property documented `@var Collection<int,
//! Training>` gets `@param \Doctrine\Common\Collections\Collection<int, \App\Training> $trainings`. Unlike Rector it
//! requires the assigned value to be the parameter itself, or `new ArrayCollection($trainings)` of it.

use php_parser::ast::{ExprAssign, Node, StmtClassMethod, StmtPropertyList};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::arraydoc::set_tag_type;
use rustor_base::rule::internal::docblock::method_leading_token_mut;
use rustor_base::rule::internal::docclass::{self, Imports};
use rustor_base::rule::internal::doctrine::{
    ARRAY_COLLECTION_CLASS, find_property, is_entity_like, is_to_many, qualified_generic_collection, tag_type,
    var_tag_type,
};
use rustor_base::rule::internal::localcallee::{each_class, is_this};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, leading_token};

/// Adds the generic Collection `@param` to setters of to-many properties.
pub struct CompleteParamDocblockFromSetterToCollection;

impl Rule for CompleteParamDocblockFromSetterToCollection {
    fn name(&self) -> &'static str {
        "doctrine-complete-param-docblock-from-setter-to-collection"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let imports = docclass::collect(root);
        let mut methods = Vec::new();
        each_class(root, &mut |class_node, class| {
            if !is_entity_like(class_node, class, &imports) {
                return;
            }
            for statement in class.stmts.iter().flatten() {
                if let Node::StmtClassMethod(method) = statement
                    && let Some((name, collection_type)) = documentable(class_node, statement, method, &imports)
                {
                    methods.push((&**method as *const StmtClassMethod<'_> as usize, name, collection_type));
                }
            }
        });
        if methods.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClassMethod(method) = node {
                let address = &**method as *const StmtClassMethod<'_> as usize;
                if let Some((_, name, collection_type)) = methods.iter().find(|(method, _, _)| *method == address) {
                    changed |= set_tag_type(arena, method_leading_token_mut(method), "@param", name, collection_type);
                }
            }
            true
        });
        changed
    }
}

/// The parameter name of a setter to document, with the collection type it gets.
fn documentable(
    class_node: &Node<'_>,
    method_node: &Node<'_>,
    method: &StmtClassMethod<'_>,
    imports: &Imports,
) -> Option<(String, String)> {
    let body = method.stmt.as_ref()?;
    let [Node::Parameter(parameter)] = method.params.as_deref().unwrap_or_default() else {
        return None;
    };
    if parameter.r#type.is_some() || parameter.variadic_tkn.is_some() {
        return None;
    }
    let parameter_name = variable_name(parameter.var.as_ref())?;
    let (list_node, list) = assigned_property(class_node, body, parameter_name)?;
    if !is_to_many(list_node, list, imports) {
        return None;
    }
    let collection_type = qualified_generic_collection(&var_tag_type(leading_token(list_node)), imports)?;
    if is_documented(method_node, parameter_name, &collection_type, imports) {
        return None;
    }
    Some((parameter_name.to_string(), collection_type))
}

/// The property the method's one `$this->property = ...` assignment writes, provided it assigns the parameter
/// or an ArrayCollection of it.
fn assigned_property<'t, 'a>(
    class_node: &'t Node<'a>,
    body: &Node<'_>,
    parameter_name: &str,
) -> Option<(&'t Node<'a>, &'t StmtPropertyList<'a>)> {
    let mut assigns: Vec<&ExprAssign<'_>> = Vec::new();
    inspect(body, &mut |node| {
        if let Node::ExprAssign(assign) = node
            && let Some(Node::ExprPropertyFetch(fetch)) = assign.var.as_ref()
            && is_this(fetch.var.as_ref())
        {
            assigns.push(assign);
        }
        true
    });
    let [assign] = assigns.as_slice() else {
        return None;
    };
    let value = assign.expr.as_ref();
    if variable_name(value.and_then(wrapped_in_array_collection).or(value)) != Some(parameter_name) {
        return None;
    }
    let Some(Node::ExprPropertyFetch(fetch)) = assign.var.as_ref() else {
        return None;
    };
    let property_name = identifier_name(fetch.prop.as_ref())?;
    let property = find_property(Some(class_node), property_name)?;
    let (list_node, list) = property.list?;
    (list.props.as_ref().is_some_and(|props| props.len() == 1)).then_some((list_node, list))
}

/// The sole argument of a `new ArrayCollection(...)`.
fn wrapped_in_array_collection<'t, 'a>(expr: &'t Node<'a>) -> Option<&'t Node<'a>> {
    let Node::ExprNew(new) = expr else {
        return None;
    };
    if !resolved_name(new.class.as_ref()?)?.eq_ignore_ascii_case(ARRAY_COLLECTION_CLASS) {
        return None;
    }
    let [Node::Argument(argument)] = new.args.as_deref()? else {
        return None;
    };
    if argument.variadic_tkn.is_some() {
        return None;
    }
    argument.expr.as_ref()
}

/// Whether a @param already spells the collection type.
fn is_documented(method_node: &Node<'_>, parameter_name: &str, collection_type: &str, imports: &Imports) -> bool {
    qualified_generic_collection(&tag_type(leading_token(method_node), "@param", parameter_name), imports)
        .is_some_and(|qualified| qualified.eq_ignore_ascii_case(collection_type))
}

fn variable_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::ExprVariable(variable)) = node else {
        return None;
    };
    identifier_name(variable.name.as_ref())
}

#[cfg(test)]
mod tests {
    use super::CompleteParamDocblockFromSetterToCollection;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&CompleteParamDocblockFromSetterToCollection, source, expected);
    }

    #[test]
    fn documents_a_setter_parameter() {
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
    #[ORM\OneToMany(targetEntity: Training::class, mappedBy: 'trainer')]
    private $trainings = [];

    public function setTrainings($trainings)
    {
        $this->trainings = $trainings;
    }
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
    #[ORM\OneToMany(targetEntity: Training::class, mappedBy: 'trainer')]
    private $trainings = [];

    /**
     * @param \Doctrine\Common\Collections\Collection<int, \App\Entity\Training> $trainings
     */
    public function setTrainings($trainings)
    {
        $this->trainings = $trainings;
    }
}"#,
        );
    }

    #[test]
    fn replaces_a_plain_param() {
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
    #[ORM\OneToMany(targetEntity: Training::class, mappedBy: 'trainer')]
    private $trainings = [];

    /**
     * @param Collection $collection
     */
    public function setTrainings($collection): void
    {
        $this->trainings = $collection;
    }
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
    #[ORM\OneToMany(targetEntity: Training::class, mappedBy: 'trainer')]
    private $trainings = [];

    /**
     * @param \Doctrine\Common\Collections\Collection<int, \App\Entity\Training> $collection
     */
    public function setTrainings($collection): void
    {
        $this->trainings = $collection;
    }
}"#,
        );
    }

    #[test]
    fn skips_an_already_documented_parameter() {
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
    #[ORM\OneToMany(targetEntity: Training::class, mappedBy: 'trainer')]
    private $trainings = [];

    /**
     * @param Collection<int, Training> $trainings
     */
    public function setTrainings($trainings)
    {
        $this->trainings = $trainings;
    }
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
    #[ORM\OneToMany(targetEntity: Training::class, mappedBy: 'trainer')]
    private $trainings = [];

    /**
     * @param Collection<int, Training> $trainings
     */
    public function setTrainings($trainings)
    {
        $this->trainings = $trainings;
    }
}"#,
        );
    }

    #[test]
    fn skips_a_setter_assigning_something_else() {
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
    #[ORM\OneToMany(targetEntity: Training::class, mappedBy: 'trainer')]
    private $trainings = [];

    public function reset($flag)
    {
        $this->trainings = new \Doctrine\Common\Collections\ArrayCollection();
    }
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
    #[ORM\OneToMany(targetEntity: Training::class, mappedBy: 'trainer')]
    private $trainings = [];

    public function reset($flag)
    {
        $this->trainings = new \Doctrine\Common\Collections\ArrayCollection();
    }
}"#,
        );
    }

    /// An entity with a setter, its docblock and the value it assigns.
    fn setter(docblock: &str, value: &str) -> String {
        format!(
            r#"<?php
namespace App;
use Doctrine\ORM\Mapping as ORM;
use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;
use App\Entity\Training;
#[ORM\Entity]
class Trainer
{{
    /**
     * @var Collection<int, Training>
     */
    #[ORM\OneToMany(targetEntity: Training::class, mappedBy: 'trainer')]
    private $trainings;

{docblock}    public function setTrainings($trainings): void
    {{
        $this->trainings = {value};
    }}
}}"#
        )
    }

    #[test]
    fn documents_a_parameter_wrapped_in_an_array_collection() {
        let docblock = "    /**\n     * @param \\Doctrine\\Common\\Collections\\Collection<int, \\App\\Entity\\Training> $trainings\n     */\n";
        check(
            &setter("", "new ArrayCollection($trainings)"),
            &setter(docblock, "new ArrayCollection($trainings)"),
        );
    }

    #[test]
    fn skips_other_wrapped_values() {
        for value in [
            "new ArrayCollection()",
            "new ArrayCollection([$trainings])",
            "new ArrayCollection(...$trainings)",
            "new TrainingCollection($trainings)",
        ] {
            let source = setter("", value);
            check(&source, &source);
        }
    }
}
