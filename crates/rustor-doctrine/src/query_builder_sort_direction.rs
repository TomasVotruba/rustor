//! Replaces the order direction strings passed to the ORM QueryBuilder, its
//! Expr and OrderBy, and the static PHP mapping driver with `SortDirection`
//! cases.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{ExprArray, ExprMethodCall, Node};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::{
    QUERY_BUILDER_CLASS, QUERY_EXPR_CLASS, QUERY_ORDER_BY_CLASS, is_instance, node_address, sort_direction_case,
    sort_direction_fetch,
};
use rustor_base::rule::internal::funccall::plain_string;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::replace;
use rustor_base::rule::internal::objecttype::{self, Resolver, Scope};

/// The QueryBuilder methods returning the builder itself, lowercased.
const FLUENT_METHODS: &[&str] = &[
    "select",
    "addselect",
    "distinct",
    "delete",
    "update",
    "from",
    "indexby",
    "join",
    "innerjoin",
    "leftjoin",
    "set",
    "where",
    "andwhere",
    "orwhere",
    "groupby",
    "addgroupby",
    "having",
    "andhaving",
    "orhaving",
    "orderby",
    "addorderby",
    "setparameter",
    "setparameters",
    "setfirstresult",
    "setmaxresults",
    "add",
    "resetdqlpart",
    "resetdqlparts",
    "setcacheable",
    "setcacheregion",
    "setlifetime",
    "setcachemode",
    "addcriteria",
];

// Mapping classes of the static PHP driver.
const CLASS_METADATA_CLASS: &str = "Doctrine\\ORM\\Mapping\\ClassMetadata";
const CLASS_METADATA_BUILDER_CLASS: &str = "Doctrine\\ORM\\Mapping\\Builder\\ClassMetadataBuilder";
const ONE_TO_MANY_ASSOCIATION_BUILDER: &str = "Doctrine\\ORM\\Mapping\\Builder\\OneToManyAssociationBuilder";
const MANY_TO_MANY_ASSOCIATION_BUILDER: &str = "Doctrine\\ORM\\Mapping\\Builder\\ManyToManyAssociationBuilder";

/// The to-many association builder methods returning the builder itself,
/// lowercased.
const ASSOCIATION_BUILDER_METHODS: &[&str] = &[
    "mappedby",
    "inversedby",
    "cascadeall",
    "cascadepersist",
    "cascaderemove",
    "cascademerge",
    "cascadedetach",
    "cascaderefresh",
    "fetchextralazy",
    "fetcheager",
    "fetchlazy",
    "addjoincolumn",
    "makeprimarykey",
    "orphanremoval",
    "setorderby",
    "setindexby",
    "setjointable",
    "addinversejoincolumn",
];

/// Replaces order direction strings with SortDirection cases.
#[derive(Default)]
pub struct QueryBuilderSortDirection {
    class_registry: Option<Arc<Registry>>,
}

impl QueryBuilderSortDirection {
    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        QueryBuilderSortDirection {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for QueryBuilderSortDirection {
    fn name(&self) -> &'static str {
        "doctrine-query-builder-sort-direction"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut directions: HashMap<usize, &'static str> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let arguments = match node {
                    Node::ExprMethodCall(call) => {
                        let Some(name) = identifier_name(call.method.as_ref()) else {
                            return;
                        };
                        let name = name.to_lowercase();
                        if let Some(order_by) = mapping_order_by_array(&resolver, call, &name, scope) {
                            collect_directions(order_by, &mut directions);
                            return;
                        }
                        if !is_order_call(&resolver, call.var.as_ref(), &name, scope) {
                            return;
                        }
                        call.args.as_deref()
                    }
                    Node::ExprNew(new) => {
                        if !is_instance(&resolver, node, scope, QUERY_ORDER_BY_CLASS) {
                            return;
                        }
                        new.args.as_deref()
                    }
                    _ => return,
                };
                let arguments = arguments.unwrap_or_default();
                if arguments.len() < 2 {
                    return;
                }
                let plain = arguments.iter().all(|argument| {
                    matches!(argument, Node::Argument(argument)
                        if argument.name.is_none() && argument.variadic_tkn.is_none() && argument.expr.is_some())
                });
                if !plain {
                    return;
                }
                let Node::Argument(argument) = &arguments[1] else {
                    return;
                };
                let Some(expr) = argument.expr.as_ref() else {
                    return;
                };
                if let Some(direction_case) = sort_direction_case(expr) {
                    directions.insert(node_address(expr), direction_case);
                }
            });
        }
        if directions.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        replace(root, &mut |node| {
            let direction_case = directions.remove(&node_address(node))?;
            let fetch = sort_direction_fetch(arena, direction_case, node);
            changed |= fetch.is_some();
            fetch
        });
        changed
    }
}

fn is_order_call<'t, 'a>(
    resolver: &Resolver<'t, 'a, '_>,
    receiver: Option<&Node<'_>>,
    name: &str,
    scope: &Scope<'t, 'a>,
) -> bool {
    match name {
        "orderby" | "addorderby" => {
            is_query_builder(resolver, receiver, scope)
                || name == "orderby"
                    && receiver.is_some_and(|expr| is_instance(resolver, expr, scope, QUERY_EXPR_CLASS))
        }
        "add" => receiver.is_some_and(|expr| is_instance(resolver, expr, scope, QUERY_ORDER_BY_CLASS)),
        _ => false,
    }
}

/// Proves a builder, or a chain of fluent calls on one.
fn is_query_builder<'t, 'a>(resolver: &Resolver<'t, 'a, '_>, expr: Option<&Node<'_>>, scope: &Scope<'t, 'a>) -> bool {
    if expr.is_some_and(|expr| is_instance(resolver, expr, scope, QUERY_BUILDER_CLASS)) {
        return true;
    }
    let Some(Node::ExprMethodCall(call)) = expr else {
        return false;
    };
    identifier_name(call.method.as_ref()).is_some_and(|name| FLUENT_METHODS.contains(&name.to_lowercase().as_str()))
        && is_query_builder(resolver, call.var.as_ref(), scope)
}

/// Matches the static PHP driver's order: the array passed to an association
/// builder's `setOrderBy()`, or the 'orderBy' entry of the array passed to
/// `ClassMetadata::mapOneToMany()`/`mapManyToMany()`.
fn mapping_order_by_array<'t, 'a>(
    resolver: &Resolver<'t, 'a, '_>,
    call: &'t ExprMethodCall<'a>,
    name: &str,
    scope: &Scope<'t, 'a>,
) -> Option<&'t ExprArray<'a>> {
    let Some(Node::Argument(argument)) = call.args.as_deref().unwrap_or_default().first() else {
        return None;
    };
    let Some(Node::ExprArray(array)) = argument.expr.as_ref() else {
        return None;
    };
    match name {
        "setorderby" => is_association_builder(resolver, call.var.as_ref(), scope).then_some(&**array),
        "maponetomany" | "mapmanytomany" => {
            if !call
                .var
                .as_ref()
                .is_some_and(|expr| is_instance(resolver, expr, scope, CLASS_METADATA_CLASS))
            {
                return None;
            }
            for item in array.items.iter().flatten() {
                let Node::ExprArrayItem(item) = item else {
                    continue;
                };
                let Some(key @ Node::ScalarString(_)) = item.key.as_ref() else {
                    continue;
                };
                if plain_string(key) != Some("orderBy") {
                    continue;
                }
                return match item.val.as_ref() {
                    Some(Node::ExprArray(order_by)) => Some(order_by),
                    _ => None,
                };
            }
            None
        }
        _ => None,
    }
}

/// Proves a to-many association builder: a typed one, one
/// `ClassMetadataBuilder::createOneToMany()`/`createManyToMany()` returns, or a
/// chain of fluent calls on one.
fn is_association_builder<'t, 'a>(
    resolver: &Resolver<'t, 'a, '_>,
    expr: Option<&Node<'_>>,
    scope: &Scope<'t, 'a>,
) -> bool {
    if expr.is_some_and(|expr| is_instance(resolver, expr, scope, ONE_TO_MANY_ASSOCIATION_BUILDER))
        || expr.is_some_and(|expr| is_instance(resolver, expr, scope, MANY_TO_MANY_ASSOCIATION_BUILDER))
    {
        return true;
    }
    let Some(Node::ExprMethodCall(call)) = expr else {
        return false;
    };
    let Some(name) = identifier_name(call.method.as_ref()) else {
        return false;
    };
    let name = name.to_lowercase();
    match name.as_str() {
        "createonetomany" | "createmanytomany" => call
            .var
            .as_ref()
            .is_some_and(|expr| is_instance(resolver, expr, scope, CLASS_METADATA_BUILDER_CLASS)),
        _ => {
            ASSOCIATION_BUILDER_METHODS.contains(&name.as_str())
                && is_association_builder(resolver, call.var.as_ref(), scope)
        }
    }
}

/// Picks each direction in an orderBy array.
fn collect_directions(array: &ExprArray<'_>, directions: &mut HashMap<usize, &'static str>) {
    for item in array.items.iter().flatten() {
        let Node::ExprArrayItem(item) = item else {
            continue;
        };
        let Some(value) = item.val.as_ref() else {
            continue;
        };
        if let Some(direction_case) = sort_direction_case(value) {
            directions.insert(node_address(value), direction_case);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::QueryBuilderSortDirection;
    use rustor_base::testing::assert_rule;

    #[test]
    fn replaces_query_builder_directions_fluent_chains_included() {
        assert_rule(
            &QueryBuilderSortDirection::default(),
            "<?php\nuse Doctrine\\ORM\\QueryBuilder;\nfunction run(QueryBuilder $qb)\n{\n    $qb->orderBy('e.id', 'ASC');\n    $qb\n        ->addOrderBy('e.name', \\Doctrine\\Common\\Collections\\Order::Ascending)\n        ->addOrderBy('e.title', 'DeSc');\n}",
            "<?php\nuse Doctrine\\ORM\\QueryBuilder;\nfunction run(QueryBuilder $qb)\n{\n    $qb->orderBy('e.id', \\SortDirection::Ascending);\n    $qb\n        ->addOrderBy('e.name', \\SortDirection::Ascending)\n        ->addOrderBy('e.title', \\SortDirection::Descending);\n}",
        );
    }

    #[test]
    fn replaces_expr_and_order_by_directions() {
        assert_rule(
            &QueryBuilderSortDirection::default(),
            "<?php\nuse Doctrine\\ORM\\Query\\Expr;\nuse Doctrine\\ORM\\Query\\Expr\\OrderBy;\nfunction run(Expr $expr, OrderBy $orderBy)\n{\n    $expr->orderBy('u.status', 'ASC');\n    $orderBy->add('u.name');\n    $orderBy->add('u.createdAt', 'desc');\n    $other = new OrderBy('u.createdAt', 'desc');\n}",
            "<?php\nuse Doctrine\\ORM\\Query\\Expr;\nuse Doctrine\\ORM\\Query\\Expr\\OrderBy;\nfunction run(Expr $expr, OrderBy $orderBy)\n{\n    $expr->orderBy('u.status', \\SortDirection::Ascending);\n    $orderBy->add('u.name');\n    $orderBy->add('u.createdAt', \\SortDirection::Descending);\n    $other = new OrderBy('u.createdAt', \\SortDirection::Descending);\n}",
        );
    }

    #[test]
    fn replaces_static_php_mapping_directions() {
        assert_rule(
            &QueryBuilderSortDirection::default(),
            "<?php\nuse Doctrine\\ORM\\Mapping\\Builder\\ClassMetadataBuilder;\nuse Doctrine\\ORM\\Mapping\\ClassMetadata;\nfunction run(ClassMetadata $metadata, ClassMetadataBuilder $builder)\n{\n    $builder->createOneToMany('fields', 'Field')->mappedBy('form')->setOrderBy(['order' => 'asc']);\n    $metadata->mapManyToMany(['fieldName' => 'groups', 'orderBy' => ['id' => 'DESC']]);\n}",
            "<?php\nuse Doctrine\\ORM\\Mapping\\Builder\\ClassMetadataBuilder;\nuse Doctrine\\ORM\\Mapping\\ClassMetadata;\nfunction run(ClassMetadata $metadata, ClassMetadataBuilder $builder)\n{\n    $builder->createOneToMany('fields', 'Field')->mappedBy('form')->setOrderBy(['order' => \\SortDirection::Ascending]);\n    $metadata->mapManyToMany(['fieldName' => 'groups', 'orderBy' => ['id' => \\SortDirection::Descending]]);\n}",
        );
    }

    #[test]
    fn skips_a_receiver_that_is_not_a_query_builder() {
        assert_rule(
            &QueryBuilderSortDirection::default(),
            "<?php\nfunction run(NotAQueryBuilder $notQb)\n{\n    $notQb->orderBy('e.id', 'ASC');\n}",
            "<?php\nfunction run(NotAQueryBuilder $notQb)\n{\n    $notQb->orderBy('e.id', 'ASC');\n}",
        );
    }
}
