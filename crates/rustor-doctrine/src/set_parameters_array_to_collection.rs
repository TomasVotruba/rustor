//! Wraps the array a proven ORM QueryBuilder's `setParameters()` takes in an ArrayCollection of Parameters, a port
//! of Rector's SetParametersArrayToCollectionRector. A local array the method passes is converted where it is
//! built, its keyed dim assignments turning into `add()` calls.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Argument, ExprArray, Node, StmtClassMethod, StmtStmtList};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::{
    ARRAY_COLLECTION_CLASS, QUERY_BUILDER_CLASS, QUERY_PARAMETER_CLASS, is_instance, node_address,
};
use rustor_base::rule::internal::nodeutil::{identifier_name, move_leading_trivia};
use rustor_base::rule::internal::nodewalk::{inspect, replace};
use rustor_base::rule::internal::objecttype::{self, Resolver, Scope};
use rustor_base::rule::internal::snippet::{parse_expression, print};
use rustor_base::rule::internal::variablescope::has_hidden_access;

/// Wraps setParameters() arrays in an ArrayCollection of Parameters.
#[derive(Default)]
pub struct SetParametersArrayToCollection {
    registry: Option<Arc<Registry>>,
}

impl SetParametersArrayToCollection {
    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(registry: Arc<Registry>) -> Self {
        SetParametersArrayToCollection {
            registry: Some(registry),
        }
    }
}

impl Rule for SetParametersArrayToCollection {
    fn name(&self) -> &'static str {
        "doctrine-set-parameters-array-to-collection"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        // address of the replaced expression -> the code replacing it
        let mut replacements: HashMap<usize, String> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let converter = Converter {
                resolver: Resolver::with_class_registry(tree, self.registry.as_deref()),
            };
            objecttype::walk(tree, &mut |node, scope| match node {
                Node::StmtClassMethod(method) => {
                    let scope = Scope {
                        function: Some(node),
                        ..scope.clone()
                    };
                    converter.refactor_method(method, &scope, &mut replacements);
                }
                Node::ExprMethodCall(_) => converter.refactor_call(node, scope, &mut replacements),
                _ => {}
            });
        }
        if replacements.is_empty() {
            return false;
        }
        let mut changed = false;
        replace(root, &mut |node| {
            let code = replacements.remove(&node_address(node))?;
            let mut replacement = parse_expression(arena, &code)?;
            move_leading_trivia(arena, node, &mut replacement);
            changed = true;
            Some(replacement)
        });
        changed
    }
}

struct Converter<'t, 'a, 'r> {
    resolver: Resolver<'t, 'a, 'r>,
}

impl<'t, 'a> Converter<'t, 'a, '_> {
    /// The single argument of a setParameters() call on a proven query builder.
    fn set_parameters_argument(&self, node: &'t Node<'a>, scope: &Scope<'t, 'a>) -> Option<&'t Argument<'a>> {
        let Node::ExprMethodCall(call) = node else {
            return None;
        };
        let Some([Node::Argument(argument)]) = call.args.as_deref() else {
            return None;
        };
        if !identifier_name(call.method.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("setParameters")) {
            return None;
        }
        if argument.expr.is_none()
            || argument.name.is_some()
            || argument.variadic_tkn.is_some()
            || argument.ampersand_tkn.is_some()
        {
            return None;
        }
        call.var
            .as_ref()
            .is_some_and(|expr| is_instance(&self.resolver, expr, scope, QUERY_BUILDER_CLASS))
            .then_some(&**argument)
    }

    fn refactor_call(&self, node: &'t Node<'a>, scope: &Scope<'t, 'a>, replacements: &mut HashMap<usize, String>) {
        let Some(argument) = self.set_parameters_argument(node, scope) else {
            return;
        };
        let Some(expr) = argument.expr.as_ref() else {
            return;
        };
        let (array, already_collection) = match expr {
            Node::ExprArray(array) => (&**array, false),
            _ => match self.collection_array(expr, scope) {
                Some(array) => (array, true),
                None => return,
            },
        };
        let Some((parameters, changed)) = self.parameters(array, scope) else {
            return;
        };
        if !changed && already_collection {
            return;
        }
        replacements.insert(node_address(expr), collection(&parameters));
    }

    /// The array a `new ArrayCollection([...])` wraps.
    fn collection_array(&self, expr: &'t Node<'a>, scope: &Scope<'t, 'a>) -> Option<&'t ExprArray<'a>> {
        let Node::ExprNew(new) = expr else {
            return None;
        };
        let Some([Node::Argument(argument)]) = new.args.as_deref() else {
            return None;
        };
        if !is_instance(&self.resolver, expr, scope, ARRAY_COLLECTION_CLASS)
            || argument.name.is_some()
            || argument.variadic_tkn.is_some()
        {
            return None;
        }
        match argument.expr.as_ref() {
            Some(Node::ExprArray(array)) => Some(array),
            _ => None,
        }
    }

    /// Renders every array item as a `new Parameter(key, value)`, keeping an item already a Parameter, and tells
    /// whether any item was wrapped. An unpacked or by-reference item, or a list mixing keyed and implicit keys,
    /// fails.
    fn parameters(&self, array: &ExprArray<'_>, scope: &Scope<'t, 'a>) -> Option<(Vec<String>, bool)> {
        let mut parameters = Vec::new();
        let mut changed = false;
        let mut keyed = 0;
        for (index, item) in array.items.iter().flatten().enumerate() {
            let Node::ExprArrayItem(item) = item else {
                continue;
            };
            let Some(value) = item.val.as_ref() else {
                continue;
            };
            if item.ellipsis_tkn.is_some() || item.ampersand_tkn.is_some() {
                return None;
            }
            if item.key.is_some() {
                keyed += 1;
            }
            if is_instance(&self.resolver, value, scope, QUERY_PARAMETER_CLASS) {
                parameters.push(print(value));
                continue;
            }
            let key = item.key.as_ref().map_or_else(|| index.to_string(), print);
            parameters.push(new_parameter(&key, &print(value)));
            changed = true;
        }
        if keyed != 0 && keyed != parameters.len() {
            return None;
        }
        Some((parameters, changed))
    }

    /// Converts a local array the method passes to setParameters() in a top-level statement. Every use of the
    /// variable must be its one top-level array assignment, ahead of the rest, a keyed dim assignment statement
    /// or the setParameters() argument; anything else keeps it an array.
    fn refactor_method(
        &self,
        method: &'t StmtClassMethod<'a>,
        scope: &Scope<'t, 'a>,
        replacements: &mut HashMap<usize, String>,
    ) {
        let Some(body_node @ Node::StmtStmtList(body)) = method.stmt.as_ref() else {
            return;
        };
        if has_hidden_access(body_node) {
            return;
        }
        for statement in body.stmts.iter().flatten() {
            let Node::StmtExpression(expression) = statement else {
                continue;
            };
            let Some(argument) = expression
                .expr
                .as_ref()
                .and_then(|expr| self.set_parameters_argument(expr, scope))
            else {
                continue;
            };
            let Some(variable @ Node::ExprVariable(typed)) = argument.expr.as_ref() else {
                continue;
            };
            if let Some(name) = identifier_name(typed.name.as_ref())
                && !is_parameter(method, name)
            {
                self.convert_variable(body_node, body, name, variable, scope, replacements);
            }
        }
    }

    fn convert_variable(
        &self,
        body_node: &'t Node<'a>,
        body: &'t StmtStmtList<'a>,
        name: &str,
        passed: &'t Node<'a>,
        scope: &Scope<'t, 'a>,
        replacements: &mut HashMap<usize, String>,
    ) {
        let mut allowed = HashSet::from([node_address(passed)]);
        let mut array_assign = None;
        for statement in body.stmts.iter().flatten() {
            let Node::StmtExpression(expression) = statement else {
                continue;
            };
            if let Some(assign_node @ Node::ExprAssign(assign)) = expression.expr.as_ref()
                && is_variable(assign.var.as_ref(), name)
                && let Some(Node::ExprArray(array)) = assign.expr.as_ref()
                && array_assign.is_none()
            {
                array_assign = Some((assign_node, assign, &**array));
                allowed.extend(assign.var.as_ref().map(node_address));
            }
        }
        let Some((array_assign_node, array_assign, array)) = array_assign else {
            return;
        };
        let mut dim_assigns = Vec::new();
        inspect(body_node, &mut |node| {
            let Node::StmtExpression(expression) = node else {
                return true;
            };
            if let Some(Node::ExprAssign(assign)) = expression.expr.as_ref()
                && let Some(Node::ExprArrayDimFetch(fetch)) = assign.var.as_ref()
                && fetch.dim.is_some()
                && is_variable(fetch.var.as_ref(), name)
                && let Some(fetch_var) = fetch.var.as_ref()
            {
                allowed.insert(node_address(fetch_var));
                dim_assigns.push((expression.expr.as_ref(), &**fetch, assign.expr.as_ref()));
            }
            true
        });

        let array_start = array_assign_node.position().map_or(0, |position| position.start_pos);
        let array_var = array_assign.var.as_ref().map(node_address);
        let mut valid = true;
        inspect(body_node, &mut |node| {
            if is_variable(Some(node), name) {
                let address = node_address(node);
                let before = node.position().is_some_and(|position| position.start_pos < array_start);
                if !allowed.contains(&address) || (Some(address) != array_var && before) {
                    valid = false;
                }
            }
            valid
        });
        if !valid {
            return;
        }
        let Some((parameters, _)) = self.parameters(array, scope) else {
            return;
        };
        let mut converted = Vec::new();
        if let Some(expr) = array_assign.expr.as_ref() {
            converted.push((node_address(expr), collection(&parameters)));
        }
        for (expression, fetch, value) in dim_assigns {
            let (Some(expression), Some(var), Some(dim), Some(value)) =
                (expression, fetch.var.as_ref(), fetch.dim.as_ref(), value)
            else {
                return;
            };
            converted.push((
                node_address(expression),
                format!("{}->add({})", print(var), new_parameter(&print(dim), &print(value))),
            ));
        }
        replacements.extend(converted);
    }
}

fn collection(parameters: &[String]) -> String {
    format!("new \\{ARRAY_COLLECTION_CLASS}([{}])", parameters.join(", "))
}

fn new_parameter(key: &str, value: &str) -> String {
    format!("new \\{QUERY_PARAMETER_CLASS}({key}, {value})")
}

fn is_parameter(method: &StmtClassMethod<'_>, name: &str) -> bool {
    method
        .params
        .iter()
        .flatten()
        .any(|parameter| matches!(parameter, Node::Parameter(parameter) if is_variable(parameter.var.as_ref(), name)))
}

fn is_variable(node: Option<&Node<'_>>, name: &str) -> bool {
    matches!(node, Some(Node::ExprVariable(variable)) if identifier_name(variable.name.as_ref()) == Some(name))
}

#[cfg(test)]
mod tests {
    use super::SetParametersArrayToCollection;
    use rustor_base::testing::assert_rule;

    fn assert_applies(source: &str, expected: &str) {
        assert_rule(&SetParametersArrayToCollection::default(), source, expected);
    }

    #[test]
    fn wraps_a_keyed_array() {
        assert_applies(
            r#"<?php
final class QueryBuilderCall
{
    public function run()
    {
        $queryBuilder = new \Doctrine\ORM\QueryBuilder();
        $queryBuilder->setParameters([
            'foo' => 'bar',
            'baz' => false
        ]);
    }
}"#,
            r#"<?php
final class QueryBuilderCall
{
    public function run()
    {
        $queryBuilder = new \Doctrine\ORM\QueryBuilder();
        $queryBuilder->setParameters(new \Doctrine\Common\Collections\ArrayCollection([new \Doctrine\ORM\Query\Parameter('foo', 'bar'), new \Doctrine\ORM\Query\Parameter('baz', false)]));
    }
}"#,
        );
    }

    #[test]
    fn keys_a_list_by_position() {
        assert_applies(
            r#"<?php
final class QueryBuilderCall
{
    public function run()
    {
        $queryBuilder = new \Doctrine\ORM\QueryBuilder();
        $queryBuilder->setParameters(['one', 'two']);
    }
}"#,
            r#"<?php
final class QueryBuilderCall
{
    public function run()
    {
        $queryBuilder = new \Doctrine\ORM\QueryBuilder();
        $queryBuilder->setParameters(new \Doctrine\Common\Collections\ArrayCollection([new \Doctrine\ORM\Query\Parameter(0, 'one'), new \Doctrine\ORM\Query\Parameter(1, 'two')]));
    }
}"#,
        );
    }

    #[test]
    fn wraps_the_values_of_an_arraycollection() {
        assert_applies(
            r#"<?php
final class QueryBuilderCall
{
    public function run()
    {
        $queryBuilder = new \Doctrine\ORM\QueryBuilder();
        $queryBuilder->setParameters(new \Doctrine\Common\Collections\ArrayCollection(['foo' => 'bar']));
    }
}"#,
            r#"<?php
final class QueryBuilderCall
{
    public function run()
    {
        $queryBuilder = new \Doctrine\ORM\QueryBuilder();
        $queryBuilder->setParameters(new \Doctrine\Common\Collections\ArrayCollection([new \Doctrine\ORM\Query\Parameter('foo', 'bar')]));
    }
}"#,
        );
    }

    #[test]
    fn skips_a_collection_of_parameters() {
        let source = r#"<?php
final class QueryBuilderCall
{
    public function run()
    {
        $queryBuilder = new \Doctrine\ORM\QueryBuilder();
        $queryBuilder->setParameters(new \Doctrine\Common\Collections\ArrayCollection([new \Doctrine\ORM\Query\Parameter('foo', 'bar')]));
    }
}"#;
        assert_applies(source, source);
    }

    #[test]
    fn converts_a_local_array_built_up_with_dim_assignments() {
        assert_applies(
            r#"<?php
final class QueryBuilderCall
{
    public function run()
    {
        $queryBuilder = new \Doctrine\ORM\QueryBuilder();
        $params = ['name' => 'John'];
        if (true) {
            $params['age'] = 18;
        }
        $queryBuilder->setParameters($params);
    }
}"#,
            r#"<?php
final class QueryBuilderCall
{
    public function run()
    {
        $queryBuilder = new \Doctrine\ORM\QueryBuilder();
        $params = new \Doctrine\Common\Collections\ArrayCollection([new \Doctrine\ORM\Query\Parameter('name', 'John')]);
        if (true) {
            $params->add(new \Doctrine\ORM\Query\Parameter('age', 18));
        }
        $queryBuilder->setParameters($params);
    }
}"#,
        );
    }

    #[test]
    fn skips_a_local_array_read_elsewhere() {
        let source = r#"<?php
final class QueryBuilderCall
{
    public function run()
    {
        $queryBuilder = new \Doctrine\ORM\QueryBuilder();
        $params = ['name' => 'John'];
        $count = count($params);
        $queryBuilder->setParameters($params);
    }
}"#;
        assert_applies(source, source);
    }

    #[test]
    fn skips_a_receiver_not_proven_a_query_builder() {
        let source = r#"<?php
function run($queryBuilder)
{
    $queryBuilder->setParameters(['foo' => 'bar']);
}"#;
        assert_applies(source, source);
    }
}
