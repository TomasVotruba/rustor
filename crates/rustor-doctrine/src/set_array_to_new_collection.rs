//! Wraps an array passed to a parameter typed as a Doctrine Collection in `new ArrayCollection()`, a port of
//! Rector's SetArrayToNewCollectionRector: an array literal, `null`, or a local variable assigned an array literal
//! once, passed to a method, static method or constructor declared in the project.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{ExprArray, IntoNode, Node, ScalarLnumber};

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::{Collector, Method, Parameter};
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::positional_arguments;
use rustor_base::rule::internal::doctrine::{CollectionTypes, new_array_collection, node_address};
use rustor_base::rule::internal::funccall::is_constant;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{leading_token, replace, set_leading_trivia};
use rustor_base::rule::internal::objecttype::{self, Resolver, Scope};
use rustor_base::rule::internal::tokens;

/// Wraps arrays passed to Collection parameters.
#[derive(Default)]
pub struct SetArrayToNewCollection {
    registry: Option<Arc<Registry>>,
    signatures: Option<Arc<Collector>>,
}

impl SetArrayToNewCollection {
    /// Reads the class hierarchy and method signatures declared across the project.
    pub fn with_registry(registry: Option<Arc<Registry>>, signatures: Option<Arc<Collector>>) -> Self {
        SetArrayToNewCollection { registry, signatures }
    }

    /// The declared method the call reaches, from one proven class.
    fn callee<'t, 'a>(
        &self,
        node: &Node<'_>,
        resolver: &Resolver<'t, 'a, '_>,
        scope: &Scope<'t, 'a>,
    ) -> Option<&Method> {
        let signatures = self.signatures.as_deref()?;
        let (class_names, method_name) = match node {
            Node::ExprMethodCall(call) => (
                resolver.object_types(call.var.as_ref()?, scope),
                identifier_name(call.method.as_ref()),
            ),
            Node::ExprStaticCall(call) => (
                resolver.class_types(call.class.as_ref()?, scope),
                identifier_name(call.call.as_ref()),
            ),
            Node::ExprNew(new) => (resolver.class_types(new.class.as_ref()?, scope), Some("__construct")),
            _ => return None,
        };
        let [class_name] = class_names?.try_into().ok()?;
        signatures.declared_method(&class_name, method_name.filter(|name| !name.is_empty())?)
    }
}

impl Rule for SetArrayToNewCollection {
    fn name(&self) -> &'static str {
        "doctrine-set-array-to-new-collection"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut wrapped = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let collection_types = CollectionTypes::new(tree, self.registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let arguments = match node {
                    Node::ExprMethodCall(call) => &call.args,
                    Node::ExprStaticCall(call) => &call.args,
                    Node::ExprNew(new) if !matches!(new.class, Some(Node::StmtClass(_))) => &new.args,
                    _ => return,
                };
                let Some(positional) = positional_arguments(arguments.as_deref().unwrap_or_default()) else {
                    return;
                };
                let mut method = None;
                for (position, argument) in positional.iter().enumerate() {
                    let Some(expr) = argument.expr.as_ref() else {
                        continue;
                    };
                    if !is_array(expr, scope, &collection_types) {
                        continue;
                    }
                    if method.is_none() {
                        method = self.callee(node, collection_types.resolver(), scope);
                        if method.is_none() {
                            return;
                        }
                    }
                    let Some(parameter) = method.and_then(|method| method.params.get(position)) else {
                        continue;
                    };
                    if parameter.variadic || parameter.by_reference {
                        continue;
                    }
                    if is_collection_parameter(parameter_type(parameter), &collection_types) {
                        wrapped.insert(node_address(expr));
                    }
                }
            });
        }
        if wrapped.is_empty() {
            return false;
        }
        let mut changed = false;
        replace(root, &mut |node| {
            if !wrapped.remove(&node_address(node)) {
                return None;
            }
            changed = true;
            let expr = std::mem::replace(node, ScalarLnumber::default().node(arena));
            let trivia = leading_token(&expr).and_then(|token| token.free_floating);
            let value = if is_constant(&expr, "null") {
                ExprArray {
                    open_bracket_tkn: Some(tokens::char_token(arena, b'[')),
                    close_bracket_tkn: Some(tokens::char_token(arena, b']')),
                    ..Default::default()
                }
                .node(arena)
            } else {
                expr
            };
            let mut collection = new_array_collection(arena, value);
            set_leading_trivia(arena, &mut collection, trivia);
            Some(collection)
        });
        changed
    }
}

/// The native type of a parameter, else its `@param` type, as PHPStan reads it.
fn parameter_type(parameter: &Parameter) -> &str {
    if parameter.r#type.text.is_empty() {
        &parameter.doc_type
    } else {
        &parameter.r#type.text
    }
}

/// Whether a type names one Collection class, nullable or not.
fn is_collection_parameter(declared: &str, collection_types: &CollectionTypes<'_, '_, '_>) -> bool {
    let names: Vec<&str> = declared
        .strip_prefix('?')
        .unwrap_or(declared)
        .split('|')
        .filter(|member| !member.is_empty() && *member != "null")
        .map(|member| member.strip_prefix('\\').unwrap_or(member))
        .collect();
    matches!(names.as_slice(), [name] if collection_types.is_collection_class(name))
}

/// Whether expr is an array literal, `null`, or a local variable assigned an array literal once.
fn is_array<'t, 'a>(expr: &Node<'_>, scope: &Scope<'t, 'a>, collection_types: &CollectionTypes<'t, 'a, '_>) -> bool {
    match expr {
        Node::ExprArray(_) => true,
        Node::ExprConstFetch(_) => is_constant(expr, "null"),
        Node::ExprVariable(_) => matches!(
            collection_types.single_assigned_value(expr, scope),
            Some(Node::ExprArray(_))
        ),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::SetArrayToNewCollection;
    use rustor_base::classresolver::Registry;
    use rustor_base::classsignature::Collector;
    use rustor_base::testing::{assert_rule, with_root};

    fn assert_applies(source: &str, expected: &str) {
        let mut registry = Registry::new();
        let mut signatures = Collector::new();
        with_root(source, |_, root| {
            registry.collect(root);
            signatures.collect(root);
        });
        assert_rule(
            &SetArrayToNewCollection::with_registry(Some(Arc::new(registry)), Some(Arc::new(signatures))),
            source,
            expected,
        );
    }

    #[test]
    fn wraps_arrays_passed_to_collection_parameters() {
        assert_applies(
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class Setter
{
    public function setItems(Collection $items, ?Collection $nextItems = null): void
    {
    }

    public function setDocblockItems($items): void
    {
    }

    public static function setStatic(Collection $items)
    {
    }
}

final class WithConstructor
{
    public function __construct(Collection $items)
    {
    }
}

final class Caller
{
    public function run()
    {
        $someVariable = [1, 2];
        $setter = new Setter();
        $setter->setItems($someVariable, [3]);
        $setter->setItems(null);
        Setter::setStatic([4]);
        return new WithConstructor($someVariable);
    }
}
"#,
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class Setter
{
    public function setItems(Collection $items, ?Collection $nextItems = null): void
    {
    }

    public function setDocblockItems($items): void
    {
    }

    public static function setStatic(Collection $items)
    {
    }
}

final class WithConstructor
{
    public function __construct(Collection $items)
    {
    }
}

final class Caller
{
    public function run()
    {
        $someVariable = [1, 2];
        $setter = new Setter();
        $setter->setItems(new \Doctrine\Common\Collections\ArrayCollection($someVariable), new \Doctrine\Common\Collections\ArrayCollection([3]));
        $setter->setItems(new \Doctrine\Common\Collections\ArrayCollection([]));
        Setter::setStatic(new \Doctrine\Common\Collections\ArrayCollection([4]));
        return new WithConstructor(new \Doctrine\Common\Collections\ArrayCollection($someVariable));
    }
}
"#,
        );
    }

    #[test]
    fn wraps_an_array_passed_to_a_local_setter() {
        assert_applies(
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class IncludeLocalSetter
{
    public function run()
    {
        $this->setItems([1]);
    }

    public function setItems(Collection $collection)
    {
    }
}
"#,
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class IncludeLocalSetter
{
    public function run()
    {
        $this->setItems(new \Doctrine\Common\Collections\ArrayCollection([1]));
    }

    public function setItems(Collection $collection)
    {
    }
}
"#,
        );
    }

    #[test]
    fn wraps_an_array_passed_to_a_parameter_typed_by_its_param_tag() {
        assert_applies(
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class DocblockSetter
{
    public function run()
    {
        $this->setItems([1]);
    }

    /**
     * @param Collection<int, Item> $items
     */
    public function setItems($items = null)
    {
    }
}
"#,
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class DocblockSetter
{
    public function run()
    {
        $this->setItems(new \Doctrine\Common\Collections\ArrayCollection([1]));
    }

    /**
     * @param Collection<int, Item> $items
     */
    public function setItems($items = null)
    {
    }
}
"#,
        );
    }

    #[test]
    fn keeps_collections_unknown_values_and_untyped_parameters() {
        let source = r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class Setter
{
    public function setItems(Collection $items, ?Collection $nextItems = null): void
    {
    }

    public function setDocblockItems($items): void
    {
    }

    public static function setStatic(Collection $items)
    {
    }
}

final class WithConstructor
{
    public function __construct(Collection $items)
    {
    }
}

final class Skip
{
    public function run(Collection $collection, $unknown)
    {
        $setter = new Setter();
        $setter->setItems($collection);
        $setter->setItems(clone $collection);
        $setter->setItems($unknown);
        $setter->setDocblockItems([1]);
        $other->setItems([1]);
    }
}
"#;
        assert_applies(source, source);
    }
}
