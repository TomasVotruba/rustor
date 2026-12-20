//! Replaces the array access Doctrine ORM 3.1 deprecated on its mapping objects
//! with a property fetch - port of Rector's
//! MappingArrayAccessToPropertyFetchRector: `$fieldMapping['columnName']`
//! becomes `$fieldMapping->columnName`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{ExprPropertyFetch, IntoNode, Node};
use php_parser::token::TokenId;
use php_parser::visitor::walk::for_each_child;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::{is_first_class_callable, string_value};
use rustor_base::rule::internal::doctrine::{all_subtypes, is_instance, is_method};
use rustor_base::rule::internal::nodeutil::node_id;
use rustor_base::rule::internal::nodeutil::{identifier, identifier_name};
use rustor_base::rule::internal::nodewalk::{inspect, replace};
use rustor_base::rule::internal::scope::{self, Scope};
use rustor_base::rule::internal::tokens;
use rustor_base::rule::internal::types::Types;
use rustor_base::rule::internal::variablescope::has_hidden_access;

const FIELD_MAPPING_CLASS: &str = "Doctrine\\ORM\\Mapping\\FieldMapping";
const CLASS_METADATA_CLASS: &str = "Doctrine\\ORM\\Mapping\\ClassMetadata";

/// The classes using the deprecated ArrayAccessImplementation trait with their
/// public properties, as of doctrine/orm 3.8; vendor/ is never scanned, so
/// they are spelled out. AssociationMapping array access is not deprecated.
const MAPPING_CLASSES: [(&str, &[&str]); 5] = [
    (
        "Doctrine\\ORM\\Mapping\\DiscriminatorColumnMapping",
        &[
            "type",
            "fieldName",
            "name",
            "length",
            "columnDefinition",
            "enumType",
            "options",
        ],
    ),
    (
        "Doctrine\\ORM\\Mapping\\EmbeddedClassMapping",
        &[
            "class",
            "columnPrefix",
            "declaredField",
            "originalField",
            "inherited",
            "declared",
        ],
    ),
    (
        FIELD_MAPPING_CLASS,
        &[
            "type",
            "fieldName",
            "columnName",
            "length",
            "id",
            "idPosition",
            "nullable",
            "notInsertable",
            "notUpdatable",
            "columnDefinition",
            "generated",
            "enumType",
            "precision",
            "scale",
            "unique",
            "index",
            "inherited",
            "originalClass",
            "originalField",
            "quoted",
            "declared",
            "declaredField",
            "options",
            "version",
            "default",
        ],
    ),
    (
        "Doctrine\\ORM\\Mapping\\JoinColumnMapping",
        &[
            "name",
            "referencedColumnName",
            "deferrable",
            "unique",
            "quoted",
            "fieldName",
            "onDelete",
            "columnDefinition",
            "nullable",
            "foreignKeyName",
            "options",
        ],
    ),
    (
        "Doctrine\\ORM\\Mapping\\JoinTableMapping",
        &[
            "name",
            "quoted",
            "foreignKeyName",
            "inverseForeignKeyName",
            "joinColumns",
            "inverseJoinColumns",
            "options",
            "schema",
        ],
    ),
];

/// Turns a literal string offset of a proven mapping object into a fetch of
/// the public property it reads, leaving an unset() alone.
#[derive(Default)]
pub struct MappingArrayAccessToPropertyFetch {
    class_registry: Option<Arc<Registry>>,
}

impl MappingArrayAccessToPropertyFetch {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        MappingArrayAccessToPropertyFetch {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for MappingArrayAccessToPropertyFetch {
    fn name(&self) -> &'static str {
        "doctrine-mapping-array-access-to-property-fetch"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut replacements: HashMap<usize, String> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let mut unset_variables = HashSet::new();
            inspect(tree, &mut |node| {
                if let Node::StmtUnset(unset) = node {
                    unset_variables.extend(unset.vars.iter().flatten().map(node_id));
                }
                true
            });
            let resolver = context.object_types(tree, self.class_registry.as_deref());
            scope::walk(tree, &mut |node, scope| {
                let Node::ExprArrayDimFetch(fetch) = node else {
                    return;
                };
                let (Some(dim), Some(var)) = (fetch.dim.as_ref(), fetch.var.as_ref()) else {
                    return;
                };
                if unset_variables.contains(&node_id(node)) {
                    return;
                }
                let Some(property_name) = string_value(dim) else {
                    return;
                };
                let property_name = String::from_utf8_lossy(&property_name).into_owned();
                for (class_name, properties) in MAPPING_CLASSES {
                    if !is_mapping(&resolver, var, scope, class_name) {
                        continue;
                    }
                    if properties.contains(&property_name.as_str()) {
                        replacements.insert(node_id(node), property_name);
                    }
                    return;
                }
            });
        }
        if replacements.is_empty() {
            return false;
        }
        let arena = context.arena;
        replace(root, &mut |node| {
            let property_name = replacements.get(&node_id(node))?;
            let Node::ExprArrayDimFetch(fetch) = node else {
                return None;
            };
            Some(
                ExprPropertyFetch {
                    var: Some(fetch.var.take()?),
                    object_operator_tkn: Some(tokens::token(arena, TokenId::T_OBJECT_OPERATOR, "->")),
                    prop: Some(identifier(arena, TokenId::T_STRING, property_name)),
                    ..Default::default()
                }
                .node(arena),
            )
        });
        true
    }
}

/// Whether expr is proven an instance of class_name, counting
/// `ClassMetadata::getFieldMapping()`, which returns a FieldMapping.
fn is_mapping<'t, 'a>(resolver: &Types<'_>, expr: &Node<'_>, scope: &Scope<'t, 'a>, class_name: &str) -> bool {
    if let Node::ExprMethodCall(call) = expr
        && class_name == FIELD_MAPPING_CLASS
        && is_method(call, &["getFieldMapping"])
        && !is_first_class_callable(call.args.as_deref().unwrap_or_default())
    {
        return call
            .var
            .as_ref()
            .is_some_and(|var| is_instance(resolver, var, scope, CLASS_METADATA_CLASS));
    }
    // reading a key of null gives null, reading a property of it warns
    let nullable = resolver
        .nullable_object_type(expr, scope)
        .is_some_and(|(_, nullable)| nullable);
    if !nullable && is_instance(resolver, expr, scope, class_name) {
        return true;
    }
    parameter_types(resolver, expr, scope).is_some_and(|names| all_subtypes(resolver, &names, class_name))
}

/// Resolves a variable declared by a parameter of a non-nullable class type
/// and never rebound. Unlike the shared resolver it counts array access on the
/// variable as a read: on an object, `$mapping['key'] = $value` calls
/// offsetSet() and keeps the object.
fn parameter_types<'t, 'a>(resolver: &Types<'_>, expr: &Node<'_>, scope: &Scope<'t, 'a>) -> Option<Vec<String>> {
    let Node::ExprVariable(variable) = expr else {
        return None;
    };
    let name = identifier_name(variable.name.as_ref())?;
    if name == "$this" {
        return None;
    }
    let (parameters, body): (&[Node<'a>], &[Node<'a>]) = match scope.function? {
        Node::StmtClassMethod(method) => (
            method.params.as_deref().unwrap_or_default(),
            std::slice::from_ref(method.stmt.as_ref()?),
        ),
        Node::StmtFunction(function) => (
            function.params.as_deref().unwrap_or_default(),
            function.stmts.as_deref().unwrap_or_default(),
        ),
        _ => return None,
    };
    if body.iter().any(has_hidden_access) || body.iter().any(|statement| rebinds(statement, None, name)) {
        return None;
    }
    for parameter in parameters {
        let Node::Parameter(parameter) = parameter else {
            continue;
        };
        if variable_name(parameter.var.as_ref()) != Some(name) {
            continue;
        }
        if parameter.ampersand_tkn.is_some() || parameter.variadic_tkn.is_some() || parameter.default_value.is_some() {
            return None;
        }
        let type_node = parameter.r#type.as_ref()?;
        return match type_node {
            Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_) => {
                resolver.type_names(type_node, scope)
            }
            _ => None,
        };
    }
    None
}

/// Whether the node may assign the variable another value, skipping nested
/// functions and classes, which have their own scope.
fn rebinds(node: &Node<'_>, parent: Option<&Node<'_>>, name: &str) -> bool {
    match node {
        Node::StmtFunction(_)
        | Node::StmtClass(_)
        | Node::StmtTrait(_)
        | Node::StmtInterface(_)
        | Node::StmtEnum(_) => {
            return false;
        }
        Node::ExprClosure(closure) => {
            return closure.uses.iter().flatten().any(|closure_use| {
                matches!(closure_use, Node::ExprClosureUse(closure_use)
                    if closure_use.ampersand_tkn.is_some() && variable_name(closure_use.var.as_ref()) == Some(name))
            });
        }
        Node::ExprVariable(_)
            if variable_name(Some(node)) == Some(name) && parent.is_some_and(|parent| writes(node, parent)) =>
        {
            return true;
        }
        _ => {}
    }
    let mut found = false;
    for_each_child(node, &mut |child| {
        found = found || rebinds(child, Some(node), name);
    });
    found
}

/// Whether parent may write the variable node it holds.
fn writes(node: &Node<'_>, parent: &Node<'_>) -> bool {
    let holds = |slot: &Option<Node<'_>>| slot.as_ref().is_some_and(|held| node_id(held) == node_id(node));
    match parent {
        Node::ExprAssignReference(_)
        | Node::ExprPreInc(_)
        | Node::ExprPreDec(_)
        | Node::ExprPostInc(_)
        | Node::ExprPostDec(_)
        | Node::ExprArrayItem(_)
        | Node::ExprList(_)
        | Node::StmtUnset(_)
        | Node::StmtGlobal(_)
        | Node::StmtStaticVar(_)
        | Node::ExprClosureUse(_) => true,
        Node::ExprAssign(assign) => holds(&assign.var),
        Node::ExprAssignBitwiseAnd(_)
        | Node::ExprAssignBitwiseOr(_)
        | Node::ExprAssignBitwiseXor(_)
        | Node::ExprAssignCoalesce(_)
        | Node::ExprAssignConcat(_)
        | Node::ExprAssignDiv(_)
        | Node::ExprAssignMinus(_)
        | Node::ExprAssignMod(_)
        | Node::ExprAssignMul(_)
        | Node::ExprAssignPlus(_)
        | Node::ExprAssignPow(_)
        | Node::ExprAssignShiftLeft(_)
        | Node::ExprAssignShiftRight(_) => true,
        Node::StmtForeach(foreach) => holds(&foreach.key) || holds(&foreach.var),
        Node::StmtCatch(catch) => holds(&catch.var),
        Node::Argument(argument) => argument.ampersand_tkn.is_some(),
        _ => false,
    }
}

fn variable_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::ExprVariable(variable)) = node else {
        return None;
    };
    identifier_name(variable.name.as_ref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&MappingArrayAccessToPropertyFetch::new(), source, expected);
    }

    #[test]
    fn fetches_mapping_properties() {
        check(
            r#"<?php
namespace App;
use Doctrine\ORM\Mapping\ClassMetadata;
use Doctrine\ORM\Mapping\EmbeddedClassMapping;
use Doctrine\ORM\Mapping\FieldMapping;

final class Some
{
    public function run(FieldMapping $fieldMapping, EmbeddedClassMapping $embedded, ClassMetadata $metadata)
    {
        $columnName = $fieldMapping['columnName'];
        $embedded['columnPrefix'] = false;
        $type = $metadata->getFieldMapping('id')['type'];
    }
}
"#,
            r#"<?php
namespace App;
use Doctrine\ORM\Mapping\ClassMetadata;
use Doctrine\ORM\Mapping\EmbeddedClassMapping;
use Doctrine\ORM\Mapping\FieldMapping;

final class Some
{
    public function run(FieldMapping $fieldMapping, EmbeddedClassMapping $embedded, ClassMetadata $metadata)
    {
        $columnName = $fieldMapping->columnName;
        $embedded->columnPrefix = false;
        $type = $metadata->getFieldMapping('id')->type;
    }
}
"#,
        );
    }

    #[test]
    fn skips_unknown_keys_unset_nullable_and_rebound_variables() {
        check(
            r#"<?php
namespace App;
use Doctrine\ORM\Mapping\AssociationMapping;
use Doctrine\ORM\Mapping\FieldMapping;

final class Some
{
    public function run(FieldMapping $fieldMapping, ?FieldMapping $nullable, FieldMapping $rebound, AssociationMapping $association, string $key)
    {
        $unknown = $fieldMapping['unknownKey'];
        $dynamic = $fieldMapping[$key];
        unset($fieldMapping['length']);
        $name = $nullable['columnName'];
        $rebound = [];
        $name = $rebound['columnName'];
        $name = $association['fieldName'];
    }
}
"#,
            r#"<?php
namespace App;
use Doctrine\ORM\Mapping\AssociationMapping;
use Doctrine\ORM\Mapping\FieldMapping;

final class Some
{
    public function run(FieldMapping $fieldMapping, ?FieldMapping $nullable, FieldMapping $rebound, AssociationMapping $association, string $key)
    {
        $unknown = $fieldMapping['unknownKey'];
        $dynamic = $fieldMapping[$key];
        unset($fieldMapping['length']);
        $name = $nullable['columnName'];
        $rebound = [];
        $name = $rebound['columnName'];
        $name = $association['fieldName'];
    }
}
"#,
        );
    }
}
