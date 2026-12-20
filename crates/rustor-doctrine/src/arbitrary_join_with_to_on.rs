//! Turns the WITH condition type of a join on a class into ON, which doctrine/orm 3 requires for an arbitrary
//! join.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Argument, Node};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::{QUERY_BUILDER_CLASS, arguments, is_instance, is_method};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::phpstring::decode;
use rustor_base::rule::internal::scope::{Scope, walk};
use rustor_base::rule::internal::snippet::{parse_expression, replacement};
use rustor_base::rule::internal::tokens;
use rustor_base::rule::internal::types::Types;

const JOIN_CLASS: &str = "Doctrine\\ORM\\Query\\Expr\\Join";

/// The ORM QueryBuilder methods returning the builder itself, so a chain of them stays on a proven builder.
const FLUENT_METHODS: [&str; 33] = [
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

/// Turns the WITH condition type of `$queryBuilder->join()`, innerJoin(), leftJoin() and `new Join()` into ON when
/// the joined target is a class: a `::class` fetch, or a string naming a class the project declares. Unlike
/// Rector, the builder must be proven an ORM QueryBuilder or a chain of its fluent calls.
#[derive(Default)]
pub struct ArbitraryJoinWithToOn {
    class_registry: Option<Arc<Registry>>,
}

impl ArbitraryJoinWithToOn {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        ArbitraryJoinWithToOn {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for ArbitraryJoinWithToOn {
    fn name(&self) -> &'static str {
        "doctrine-arbitrary-join-with-to-on"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        // condition type argument address -> whether it is a 'WITH' string, else a `Join::WITH` fetch
        let mut condition_types = HashMap::new();
        {
            let resolver = context.object_types(root, self.class_registry.as_deref());
            walk(root, &mut |node, scope| {
                if let Some(found) = self.condition_type(node, scope, &resolver) {
                    condition_types.insert(found.0, found.1);
                }
            });
        }
        if condition_types.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            let Node::Argument(argument) = node else {
                return true;
            };
            let Some(&is_string) = condition_types.get(&(&**argument as *const Argument<'_> as usize)) else {
                return true;
            };
            let Some(expr) = argument.expr.as_mut() else {
                return true;
            };
            if is_string {
                if let Some(on) = parse_expression(arena, "'ON'") {
                    *expr = replacement(arena, on, expr);
                }
                return true;
            }
            if let Node::ExprClassConstFetch(fetch) = expr
                && let Some(Node::Identifier(identifier)) = fetch.r#const.as_mut()
            {
                identifier.value = Some(b"ON");
                if let Some(token) = identifier.identifier_tkn {
                    identifier.identifier_tkn = Some(tokens::with_value(arena, token, "ON"));
                }
            }
            true
        });
        true
    }
}

impl ArbitraryJoinWithToOn {
    fn condition_type<'t, 'a>(
        &self,
        node: &Node<'_>,
        scope: &Scope<'t, 'a>,
        resolver: &Types<'_>,
    ) -> Option<(usize, bool)> {
        let (argument_nodes, join_position) = match node {
            Node::ExprMethodCall(call) => {
                if !is_method(call, &["join", "innerJoin", "leftJoin"])
                    || !is_query_builder(resolver, call.var.as_ref()?, scope)
                {
                    return None;
                }
                (call.args.as_deref(), 0)
            }
            Node::ExprNew(new) => {
                if !new
                    .class
                    .as_ref()
                    .and_then(resolved_name)
                    .unwrap_or_default()
                    .trim_start_matches('\\')
                    .eq_ignore_ascii_case(JOIN_CLASS)
                {
                    return None;
                }
                (new.args.as_deref(), 1)
            }
            _ => return None,
        };
        let arguments = arguments(argument_nodes)?;
        if arguments.len() < join_position + 3
            || arguments
                .iter()
                .any(|argument| argument.name.is_some() || argument.variadic_tkn.is_some())
        {
            return None;
        }
        let condition_type = arguments[join_position + 2];
        let condition = condition_type.expr.as_ref()?;
        let is_with_string = is_with(condition);
        if !is_with_string && !is_with_fetch(condition) {
            return None;
        }
        if !self.is_class_name(arguments[join_position].expr.as_ref()?) {
            return None;
        }
        Some((condition_type as *const Argument<'_> as usize, is_with_string))
    }

    /// Matches a `::class` fetch, or a string naming a class the project declares; a dotted string is an
    /// association path.
    fn is_class_name(&self, expr: &Node<'_>) -> bool {
        if let Node::ExprClassConstFetch(fetch) = expr {
            return identifier_name(fetch.r#const.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("class"));
        }
        let Some(text) = string_value(expr) else {
            return false;
        };
        if text.is_empty() || text.contains('.') {
            return false;
        }
        self.class_registry
            .as_ref()
            .is_some_and(|registry| registry.is_unique(text.trim_start_matches('\\')))
    }
}

/// Proves an ORM QueryBuilder, or a chain of fluent calls on one.
fn is_query_builder<'t, 'a>(resolver: &Types<'_>, expr: &Node<'_>, scope: &Scope<'t, 'a>) -> bool {
    if is_instance(resolver, expr, scope, QUERY_BUILDER_CLASS) {
        return true;
    }
    let Node::ExprMethodCall(call) = expr else {
        return false;
    };
    identifier_name(call.method.as_ref()).is_some_and(|name| FLUENT_METHODS.contains(&name.to_lowercase().as_str()))
        && call
            .var
            .as_ref()
            .is_some_and(|receiver| is_query_builder(resolver, receiver, scope))
}

/// Matches a 'WITH' string in any casing.
fn is_with(expr: &Node<'_>) -> bool {
    string_value(expr).is_some_and(|text| text.eq_ignore_ascii_case("WITH"))
}

/// Matches `Join::WITH`.
fn is_with_fetch(expr: &Node<'_>) -> bool {
    let Node::ExprClassConstFetch(fetch) = expr else {
        return false;
    };
    if !matches!(fetch.r#const, Some(Node::Identifier(_)))
        || !identifier_name(fetch.r#const.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("WITH"))
    {
        return false;
    }
    fetch
        .class
        .as_ref()
        .and_then(resolved_name)
        .unwrap_or_default()
        .trim_start_matches('\\')
        .eq_ignore_ascii_case(JOIN_CLASS)
}

fn string_value(expr: &Node<'_>) -> Option<String> {
    let Node::ScalarString(literal) = expr else {
        return None;
    };
    decode(literal.value.unwrap_or_default()).map(|(value, _)| String::from_utf8_lossy(&value).into_owned())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::ArbitraryJoinWithToOn;
    use rustor_base::classresolver::Registry;
    use rustor_base::testing::{assert_rule, with_root};

    fn check(source: &str, expected: &str) {
        let mut registry = Registry::new();
        with_root(source, |_, root| registry.collect(root));
        assert_rule(
            &ArbitraryJoinWithToOn::with_registry(Arc::new(registry)),
            source,
            expected,
        );
    }

    #[test]
    fn switches_with_to_on_for_a_class_join() {
        check(
            r#"<?php
use Doctrine\ORM\Query\Expr\Join;
use Doctrine\ORM\QueryBuilder;

final class Address
{
}

function run(QueryBuilder $queryBuilder)
{
    $queryBuilder->join(Address::class, 'a', Join::WITH, 'a.user = u.id');
    $queryBuilder->select('u')->leftJoin('Address', 'a', 'with', 'a.user = u.id');
    return new Join(Join::LEFT_JOIN, Address::class, 'a', Join::WITH, 'a.user = u.id');
}"#,
            r#"<?php
use Doctrine\ORM\Query\Expr\Join;
use Doctrine\ORM\QueryBuilder;

final class Address
{
}

function run(QueryBuilder $queryBuilder)
{
    $queryBuilder->join(Address::class, 'a', Join::ON, 'a.user = u.id');
    $queryBuilder->select('u')->leftJoin('Address', 'a', 'ON', 'a.user = u.id');
    return new Join(Join::LEFT_JOIN, Address::class, 'a', Join::ON, 'a.user = u.id');
}"#,
        );
    }

    #[test]
    fn skips_associations_unknown_classes_and_other_builders() {
        check(
            r#"<?php
use Doctrine\ORM\Query\Expr\Join;
use Doctrine\ORM\QueryBuilder;

function run(QueryBuilder $queryBuilder, \Doctrine\DBAL\Query\QueryBuilder $dbalQueryBuilder, string $entityClass)
{
    $queryBuilder->leftJoin('u.address', 'a', Join::WITH, 'a.active = 1');
    $queryBuilder->leftJoin('App\Entity\Missing', 'a', Join::WITH, 'a.user = u.id');
    $queryBuilder->leftJoin($entityClass, 'a', Join::WITH, 'a.user = u.id');
    $dbalQueryBuilder->leftJoin(Address::class, 'a', Join::WITH, 'a.user = u.id');
    $queryBuilder->getEntityManager()->createQueryBuilder()->leftJoin(Address::class, 'a', Join::WITH, 'a.user = u.id');
}"#,
            r#"<?php
use Doctrine\ORM\Query\Expr\Join;
use Doctrine\ORM\QueryBuilder;

function run(QueryBuilder $queryBuilder, \Doctrine\DBAL\Query\QueryBuilder $dbalQueryBuilder, string $entityClass)
{
    $queryBuilder->leftJoin('u.address', 'a', Join::WITH, 'a.active = 1');
    $queryBuilder->leftJoin('App\Entity\Missing', 'a', Join::WITH, 'a.user = u.id');
    $queryBuilder->leftJoin($entityClass, 'a', Join::WITH, 'a.user = u.id');
    $dbalQueryBuilder->leftJoin(Address::class, 'a', Join::WITH, 'a.user = u.id');
    $queryBuilder->getEntityManager()->createQueryBuilder()->leftJoin(Address::class, 'a', Join::WITH, 'a.user = u.id');
}"#,
        );
    }
}
