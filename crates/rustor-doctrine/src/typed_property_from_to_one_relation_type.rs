//! Types a to-one relation property as its nullable target, a port of Rector's
//! TypedPropertyFromToOneRelationTypeRector: `@ORM\ManyToOne(targetEntity="Company")` or `#[ORM\OneToOne(...)]`
//! becomes `?\App\Company $company = null`. A relation is always nullable, as an entity exists before its relation
//! is set. Requires PHP 7.4+.
//!
//! An attribute's target entity must be a scanned class, as Rector requires it to exist. Beyond Rector it leaves
//! alone a property a subclass, an ancestor or a trait may redeclare, and a property with a default other than null.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::Node;
use php_parser::version::Version;
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docclass::{self, Imports};
use rustor_base::rule::internal::doctrine::{
    MANY_TO_ONE_CLASS, ONE_TO_ONE_CLASS, add_property_type, annotation_value, attribute, doc_annotation,
    named_argument, node_address, typeable_properties,
};
use rustor_base::rule::internal::doctrineannotation::Kind;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::phpstring::decode;

const TO_ONE_CLASSES: [&str; 2] = [MANY_TO_ONE_CLASS, ONE_TO_ONE_CLASS];

/// Types the to-one relation properties.
#[derive(Default)]
pub struct TypedPropertyFromToOneRelationType {
    php_version: Option<Version>,
    registry: Option<Arc<Registry>>,
}

impl TypedPropertyFromToOneRelationType {
    /// Sees the classes declared in other files.
    pub fn with_registry(php_version: Option<Version>, registry: Option<Arc<Registry>>) -> Self {
        TypedPropertyFromToOneRelationType { php_version, registry }
    }
}

impl Rule for TypedPropertyFromToOneRelationType {
    fn name(&self) -> &'static str {
        "doctrine-typed-property-from-to-one-relation-type"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["toone"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 4)))
        {
            return false;
        }
        let arena = context.arena;
        let mut typed: HashMap<usize, String> = HashMap::new();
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
            let imports = docclass::collect(tree);
            inspect(tree, &mut |node| {
                let Node::StmtClass(class) = node else {
                    return true;
                };
                let class_name = attributes_resolved_name(&class.attributes).unwrap_or_default();
                for property in typeable_properties(class, registry) {
                    if property.property.expr.is_some() && !property.has_null_default() {
                        continue;
                    }
                    if let Some(target) = target_entity(property.list_node, class_name, &imports, registry) {
                        typed.insert(node_address(property.list_node), format!("?\\{target}"));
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
                && let Some(type_text) = typed.remove(&address)
            {
                add_property_type(arena, list, &type_text, true);
            }
            true
        });
        true
    }
}

/// The class a to-one mapping targets: from the annotation, else from the attribute.
fn target_entity(list_node: &Node<'_>, class_name: &str, imports: &Imports, registry: &Registry) -> Option<String> {
    if let Some(annotation) = doc_annotation(list_node, imports, &TO_ONE_CLASSES) {
        let value = annotation_value(&annotation, "targetEntity")?;
        if !matches!(value.kind, Kind::String | Kind::Identifier) {
            return None;
        }
        let target = value.text.strip_suffix("::class").unwrap_or(&value.text);
        return annotation_target(target, class_name, imports);
    }
    let Node::StmtPropertyList(list) = list_node else {
        return None;
    };
    let argument = named_argument(attribute(list.attr_groups.as_deref(), &TO_ONE_CLASSES), "targetEntity")?;
    let target = match argument.expr.as_ref()? {
        Node::ExprClassConstFetch(fetch) => {
            if !identifier_name(fetch.r#const.as_ref())?.eq_ignore_ascii_case("class") {
                return None;
            }
            fetch
                .class
                .as_ref()
                .and_then(resolved_name)
                .unwrap_or_default()
                .to_string()
        }
        Node::ScalarString(literal) => {
            let (decoded, _) = decode(literal.value.unwrap_or_default())?;
            String::from_utf8(decoded).ok()?
        }
        _ => return None,
    };
    let target = target.strip_prefix('\\').unwrap_or(&target);
    (!target.is_empty() && registry.is_unique(target)).then(|| target.to_string())
}

/// Resolves an annotation's target entity as Doctrine does: a qualified name is fully qualified, an unqualified one
/// sits in the entity's namespace. An unqualified name a `use` import points elsewhere is declined, as Rector would
/// follow the import.
fn annotation_target(target: &str, class_name: &str, imports: &Imports) -> Option<String> {
    let target = target.strip_prefix('\\').unwrap_or(target);
    if target.is_empty() || target.contains('\\') {
        return (!target.is_empty()).then(|| target.to_string());
    }
    let namespace = match class_name.rfind('\\') {
        Some(index) => format!(
            "{}\\",
            class_name[..index].strip_prefix('\\').unwrap_or(&class_name[..index])
        ),
        None => String::new(),
    };
    let qualified = format!("{namespace}{target}");
    imports
        .resolve(target)
        .is_some_and(|resolved| resolved.eq_ignore_ascii_case(&qualified))
        .then_some(qualified)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::TypedPropertyFromToOneRelationType;
    use rustor_base::classresolver::Registry;
    use rustor_base::testing::{assert_rule, with_root};

    fn assert_applies(source: &str, expected: &str) {
        let mut registry = Registry::new();
        with_root(source, |_, root| registry.collect(root));
        assert_rule(
            &TypedPropertyFromToOneRelationType::with_registry(None, Some(Arc::new(registry))),
            source,
            expected,
        );
    }

    #[test]
    fn types_to_one_relations_as_their_nullable_target() {
        assert_applies(
            r#"<?php
namespace App\Entity;

use Doctrine\ORM\Mapping as ORM;

class Company
{
}

class User
{
    /**
     * @ORM\ManyToOne(targetEntity="Company", inversedBy="users")
     */
    private $company;

    #[ORM\OneToOne(targetEntity: Company::class)]
    private $other;
}"#,
            r#"<?php
namespace App\Entity;

use Doctrine\ORM\Mapping as ORM;

class Company
{
}

class User
{
    /**
     * @ORM\ManyToOne(targetEntity="Company", inversedBy="users")
     */
    private ?\App\Entity\Company $company = null;

    #[ORM\OneToOne(targetEntity: Company::class)]
    private ?\App\Entity\Company $other = null;
}"#,
        );
    }

    #[test]
    fn leaves_an_attribute_target_that_is_not_scanned_untouched() {
        let source = r#"<?php
use Doctrine\ORM\Mapping as ORM;

class User
{
    #[ORM\OneToOne(targetEntity: Missing::class)]
    private $other;
}"#;
        assert_applies(source, source);
    }

    #[test]
    fn leaves_a_property_an_ancestor_declares_untouched() {
        let source = r#"<?php
use Doctrine\ORM\Mapping as ORM;

abstract class Base
{
    protected $company;
}

final class User extends Base
{
    /**
     * @ORM\OneToOne(targetEntity="\App\Company")
     */
    protected $company;
}"#;
        assert_applies(source, source);
    }
}
