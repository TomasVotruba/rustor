//! Replaces the `\PDO::PARAM_*` types passed to DBAL with the
//! `\Doctrine\DBAL\ParameterType` constants DBAL 3 expects.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Argument, ExprMethodCall, Node};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::is_first_class_callable;
use rustor_base::rule::internal::doctrine::{
    DBAL_CONNECTION_CLASS, DBAL_QUERY_BUILDER_CLASS, DBAL_STATEMENT_CLASS, is_instance, method_name, node_address,
};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::replace;
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::snippet;

const PARAMETER_TYPE_CLASS: &str = "Doctrine\\DBAL\\ParameterType";

const PDO_TO_PARAMETER_TYPE: &[(&str, &str)] = &[
    ("PARAM_NULL", "NULL"),
    ("PARAM_INT", "INTEGER"),
    ("PARAM_STR", "STRING"),
    ("PARAM_LOB", "LARGE_OBJECT"),
    ("PARAM_BOOL", "BOOLEAN"),
];

/// The types argument of a method: its position and name.
type TypesArgument = (usize, &'static str);

const CONNECTION_TYPES: TypesArgument = (2, "types");

/// Per class, the methods taking parameter types, by lowercased method name.
const TYPES_ARGUMENTS: &[(&str, &[(&str, TypesArgument)])] = &[
    (
        DBAL_CONNECTION_CLASS,
        &[
            ("executequery", CONNECTION_TYPES),
            ("executestatement", CONNECTION_TYPES),
            ("executecachequery", CONNECTION_TYPES),
            ("fetchassociative", CONNECTION_TYPES),
            ("fetchnumeric", CONNECTION_TYPES),
            ("fetchone", CONNECTION_TYPES),
            ("fetchallnumeric", CONNECTION_TYPES),
            ("fetchallassociative", CONNECTION_TYPES),
            ("fetchallkeyvalue", CONNECTION_TYPES),
            ("fetchallassociativeindexed", CONNECTION_TYPES),
            ("fetchfirstcolumn", CONNECTION_TYPES),
            ("iteratenumeric", CONNECTION_TYPES),
            ("iterateassociative", CONNECTION_TYPES),
            ("iteratekeyvalue", CONNECTION_TYPES),
            ("iterateassociativeindexed", CONNECTION_TYPES),
            ("iteratecolumn", CONNECTION_TYPES),
            ("insert", CONNECTION_TYPES),
            ("update", (3, "types")),
            ("delete", CONNECTION_TYPES),
        ],
    ),
    (DBAL_STATEMENT_CLASS, &[("bindvalue", (2, "type"))]),
    (
        DBAL_QUERY_BUILDER_CLASS,
        &[
            ("setparameter", (2, "type")),
            ("setparameters", (1, "types")),
            ("createnamedparameter", (1, "type")),
            ("createpositionalparameter", (1, "type")),
        ],
    ),
];

/// Turns `$connection->executeQuery($sql, [1], [\PDO::PARAM_INT])` into
/// `->executeQuery($sql, [1], [\Doctrine\DBAL\ParameterType::INTEGER])`, on a
/// receiver proven a DBAL Connection, Statement or QueryBuilder.
#[derive(Default)]
pub struct PdoParamTypeToParameterType {
    class_registry: Option<Arc<Registry>>,
}

impl PdoParamTypeToParameterType {
    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        PdoParamTypeToParameterType {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for PdoParamTypeToParameterType {
    fn name(&self) -> &'static str {
        "doctrine-pdo-param-type-to-parameter-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut replacements: HashMap<usize, Node<'a>> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                if is_first_class_callable(call.args.as_deref().unwrap_or_default()) {
                    return;
                }
                let Some(argument) = match_types_argument(call, &mut |class_name| {
                    call.var
                        .as_ref()
                        .is_some_and(|expr| is_instance(&resolver, expr, scope, class_name))
                }) else {
                    return;
                };
                let Some(expr) = argument.expr.as_ref() else {
                    return;
                };
                let mut collect = |value: &Node<'a>| {
                    if let Some(replacement) = parameter_type(value) {
                        let built = snippet::parse_expression(arena, &replacement)
                            .map(|fetch| snippet::replacement(arena, fetch, value));
                        if let Some(built) = built {
                            replacements.insert(node_address(value), built);
                        }
                    }
                };
                if let Node::ExprArray(array) = expr {
                    for item in array.items.iter().flatten() {
                        if let Node::ExprArrayItem(item) = item
                            && let Some(value) = item.val.as_ref()
                        {
                            collect(value);
                        }
                    }
                    return;
                }
                collect(expr);
            });
        }
        if replacements.is_empty() {
            return false;
        }
        replace(root, &mut |node| replacements.remove(&node_address(node)));
        true
    }
}

/// The types argument of a call to a method of the first class the receiver is
/// proven to be, by name or by position.
fn match_types_argument<'t, 'a>(
    call: &'t ExprMethodCall<'a>,
    is_instance: &mut dyn FnMut(&str) -> bool,
) -> Option<&'t Argument<'a>> {
    let method = method_name(call)?.to_lowercase();
    for (class_name, methods) in TYPES_ARGUMENTS {
        let Some((_, (position, name))) = methods.iter().find(|(candidate, _)| *candidate == method) else {
            continue;
        };
        if !is_instance(class_name) {
            continue;
        }
        for (index, argument) in call.args.iter().flatten().enumerate() {
            let Node::Argument(argument) = argument else {
                return None;
            };
            if argument.variadic_tkn.is_some() {
                return None;
            }
            if argument.name.is_some() {
                if identifier_name(argument.name.as_ref()) == Some(*name) {
                    return Some(argument);
                }
                continue;
            }
            if index == *position {
                return Some(argument);
            }
        }
        return None;
    }
    None
}

/// The ParameterType constant fetch replacing a `\PDO::PARAM_*` fetch.
fn parameter_type(expr: &Node<'_>) -> Option<String> {
    let Node::ExprClassConstFetch(fetch) = expr else {
        return None;
    };
    let class = fetch.class.as_ref().and_then(resolved_name).unwrap_or_default();
    if !class.strip_prefix('\\').unwrap_or(class).eq_ignore_ascii_case("PDO") {
        return None;
    }
    let constant = identifier_name(fetch.r#const.as_ref())?;
    let (_, parameter_type) = PDO_TO_PARAMETER_TYPE.iter().find(|(pdo, _)| *pdo == constant)?;
    Some(format!("\\{PARAMETER_TYPE_CLASS}::{parameter_type}"))
}

#[cfg(test)]
mod tests {
    use super::PdoParamTypeToParameterType;
    use rustor_base::testing::assert_rule;

    #[test]
    fn replaces_types_of_a_connection_call() {
        assert_rule(
            &PdoParamTypeToParameterType::default(),
            "<?php\nnamespace App;\nuse Doctrine\\DBAL\\Connection;\n\nfinal class Some\n{\n    public function run(Connection $connection)\n    {\n        $connection->executeQuery('SELECT 1', [1], [\\PDO::PARAM_INT, \\PDO::PARAM_STR]);\n        $connection->update('t', ['a' => 1], ['id' => 2], types: ['id' => \\PDO::PARAM_BOOL]);\n    }\n}\n",
            "<?php\nnamespace App;\nuse Doctrine\\DBAL\\Connection;\n\nfinal class Some\n{\n    public function run(Connection $connection)\n    {\n        $connection->executeQuery('SELECT 1', [1], [\\Doctrine\\DBAL\\ParameterType::INTEGER, \\Doctrine\\DBAL\\ParameterType::STRING]);\n        $connection->update('t', ['a' => 1], ['id' => 2], types: ['id' => \\Doctrine\\DBAL\\ParameterType::BOOLEAN]);\n    }\n}\n",
        );
    }

    #[test]
    fn replaces_a_single_type_of_a_query_builder_call() {
        assert_rule(
            &PdoParamTypeToParameterType::default(),
            "<?php\nnamespace App;\nuse Doctrine\\DBAL\\Query\\QueryBuilder;\n\nfinal class Some\n{\n    public function run(QueryBuilder $queryBuilder)\n    {\n        $queryBuilder->setParameter('id', 10, \\PDO::PARAM_LOB);\n    }\n}\n",
            "<?php\nnamespace App;\nuse Doctrine\\DBAL\\Query\\QueryBuilder;\n\nfinal class Some\n{\n    public function run(QueryBuilder $queryBuilder)\n    {\n        $queryBuilder->setParameter('id', 10, \\Doctrine\\DBAL\\ParameterType::LARGE_OBJECT);\n    }\n}\n",
        );
    }

    #[test]
    fn skips_other_arguments_constants_and_receivers() {
        assert_rule(
            &PdoParamTypeToParameterType::default(),
            "<?php\nnamespace App;\nuse Doctrine\\DBAL\\Connection;\n\nfinal class Some\n{\n    public function run(Connection $connection, \\PDOStatement $statement, $unknown)\n    {\n        $connection->executeQuery('SELECT 1', [\\PDO::PARAM_INT]);\n        $connection->executeQuery('SELECT 1', [1], [\\PDO::PARAM_STR_CHAR]);\n        $statement->bindValue(1, 10, \\PDO::PARAM_INT);\n        $unknown->executeQuery('SELECT 1', [1], [\\PDO::PARAM_INT]);\n    }\n}\n",
            "<?php\nnamespace App;\nuse Doctrine\\DBAL\\Connection;\n\nfinal class Some\n{\n    public function run(Connection $connection, \\PDOStatement $statement, $unknown)\n    {\n        $connection->executeQuery('SELECT 1', [\\PDO::PARAM_INT]);\n        $connection->executeQuery('SELECT 1', [1], [\\PDO::PARAM_STR_CHAR]);\n        $statement->bindValue(1, 10, \\PDO::PARAM_INT);\n        $unknown->executeQuery('SELECT 1', [1], [\\PDO::PARAM_INT]);\n    }\n}\n",
        );
    }
}
