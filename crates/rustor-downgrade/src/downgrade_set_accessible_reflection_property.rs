//! Adds the setAccessible(true) call PHP 8.0 and older need before a ReflectionProperty or ReflectionMethod
//! reaches a private member, guarded by `PHP_VERSION_ID < 80100`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Arena, Node, StmtForeach, Vec};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::{is_instance, node_id, statements, variable};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{
    clone, indentation, leading_token, rewrite_statements, set_leading_trivia, token_text,
};
use rustor_base::rule::internal::scope::{self, Scope};
use rustor_base::rule::internal::tokens::{whitespace, with_trivia};
use rustor_base::rule::internal::types::Types;

/// Names the variable a returned reflection is assigned to.
const RETURN_VARIABLE: &str = "$reflection";

/// Inserts the guarded setAccessible(true) call.
#[derive(Default)]
pub struct DowngradeSetAccessibleReflectionProperty {
    class_registry: Option<Arc<Registry>>,
}

impl DowngradeSetAccessibleReflectionProperty {
    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        DowngradeSetAccessibleReflectionProperty {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for DowngradeSetAccessibleReflectionProperty {
    fn name(&self) -> &'static str {
        "downgrade-set-accessible-reflection-property"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["reflectionproperty", "reflectionmethod", "getproperties", "getmethods"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut reflection_loops = HashSet::new();
        let mut return_variable_taken = false;
        {
            let tree: &Node<'a> = root;
            let resolver = context.object_types(tree, self.class_registry.as_deref());
            scope::walk(tree, &mut |node, scope| match node {
                Node::StmtForeach(foreach) if is_reflection_members_call(&resolver, foreach.expr.as_ref(), scope) => {
                    reflection_loops.insert(node_id(node));
                }
                Node::ExprVariable(variable)
                    if identifier_name(variable.name.as_ref()).is_none_or(|name| name == RETURN_VARIABLE) =>
                {
                    return_variable_taken = true;
                }
                _ => {}
            });
        }

        let arena = context.arena;
        let mut changed = false;
        rewrite_statements(root, &mut |statements| {
            if statements.is_empty() {
                return;
            }
            let guarded_next: std::vec::Vec<bool> = (0..statements.len())
                .map(|index| {
                    let next = statements.get(index + 1);
                    is_set_accessible_call(next) || is_guarded_set_accessible_call(next)
                })
                .collect();
            let original = std::mem::replace(statements, Vec::new_in(arena));
            for (index, mut statement) in original.into_iter().enumerate() {
                if reflection_loops.contains(&node_id(&statement)) {
                    let indent = indentation(&statement);
                    if let Node::StmtForeach(foreach) = &mut statement {
                        changed |= guard_loop(arena, foreach, &indent);
                    }
                }
                match &statement {
                    Node::StmtExpression(expression) => {
                        if let Some(Node::ExprAssign(assign)) = expression.expr.as_ref()
                            && is_reflection_new(assign.expr.as_ref())
                            && !guarded_next[index]
                        {
                            let guard = assign
                                .var
                                .as_ref()
                                .and_then(|var| guard_statement(arena, clone(arena, var), &indentation(&statement)));
                            statements.push(statement);
                            if let Some(guard) = guard {
                                statements.push(guard);
                                changed = true;
                            }
                            continue;
                        }
                    }
                    Node::StmtReturn(statement_return)
                        if !return_variable_taken && is_reflection_new(statement_return.expr.as_ref()) =>
                    {
                        for prepended in assign_returned(arena, &mut statement) {
                            statements.push(prepended);
                            changed = true;
                        }
                    }
                    _ => {}
                }
                statements.push(statement);
            }
        });
        changed
    }
}

fn is_reflection_new(expr: Option<&Node<'_>>) -> bool {
    let Some(Node::ExprNew(new_expr)) = expr else {
        return false;
    };
    let name = new_expr.class.as_ref().and_then(resolved_name).unwrap_or_default();
    let name = name.strip_prefix('\\').unwrap_or(name);
    name.eq_ignore_ascii_case("ReflectionProperty") || name.eq_ignore_ascii_case("ReflectionMethod")
}

fn is_reflection_members_call<'t, 'a>(resolver: &Types<'_>, expr: Option<&Node<'_>>, scope: &Scope<'t, 'a>) -> bool {
    let Some(Node::ExprMethodCall(call)) = expr else {
        return false;
    };
    let Some(name) = identifier_name(call.method.as_ref()) else {
        return false;
    };
    if !name.eq_ignore_ascii_case("getProperties") && !name.eq_ignore_ascii_case("getMethods") {
        return false;
    }
    call.var
        .as_ref()
        .is_some_and(|var| is_instance(resolver, var, scope, "ReflectionClass"))
}

/// Makes the guarded call the first statement of the loop body, the loop sitting at loop_indent, reporting
/// whether it added it.
fn guard_loop<'a>(arena: &'a Arena, foreach: &mut StmtForeach<'a>, loop_indent: &str) -> bool {
    let Some(variable @ Node::ExprVariable(_)) = foreach.var.as_ref() else {
        return false;
    };
    let Some(Node::StmtStmtList(body)) = foreach.stmt.as_mut() else {
        return false;
    };
    let first = body.stmts.as_ref().and_then(|stmts| stmts.first());
    let indent = match first {
        Some(first) => indentation(first),
        None => format!("{loop_indent}    "),
    };
    if is_set_accessible_call(first) || is_guarded_set_accessible_call(first) {
        return false;
    }
    let Some(guard) = guard_statement(arena, clone(arena, variable), &indent) else {
        return false;
    };
    let stmts = body.stmts.get_or_insert_with(|| Vec::new_in(arena));
    stmts.insert(0, guard);
    true
}

/// Moves a returned `new` into the return variable, returning the assignment and guard to put in front of the
/// return.
fn assign_returned<'a>(arena: &'a Arena, statement: &mut Node<'a>) -> std::vec::Vec<Node<'a>> {
    let indent = indentation(statement);
    let leading = leading_token(statement).map(|token| token.free_floating);
    let Node::StmtReturn(statement_return) = statement else {
        return std::vec::Vec::new();
    };
    let Some(returned) = statement_return.expr.as_ref() else {
        return std::vec::Vec::new();
    };
    let code = format!("\n{indent}{RETURN_VARIABLE} = $__new;");
    let Some(assignment) = statements(arena, &code, HashMap::from([("new", clone(arena, returned))])) else {
        return std::vec::Vec::new();
    };
    if assignment.len() != 1 {
        return std::vec::Vec::new();
    }
    let Some(guard) = guard_statement(arena, variable(arena, RETURN_VARIABLE), &indent) else {
        return std::vec::Vec::new();
    };
    let Some(mut assignment) = assignment.into_iter().next() else {
        return std::vec::Vec::new();
    };
    if let Some(trivia) = leading {
        set_leading_trivia(arena, &mut assignment, trivia);
    }
    if let Some(return_tkn) = statement_return.return_tkn {
        statement_return.return_tkn = Some(with_trivia(
            arena,
            return_tkn,
            whitespace(arena, &format!("\n{indent}")),
        ));
    }
    let mut returned_variable = variable(arena, RETURN_VARIABLE);
    set_leading_trivia(arena, &mut returned_variable, whitespace(arena, " "));
    statement_return.expr = Some(returned_variable);
    vec![assignment, guard]
}

/// Builds `if (PHP_VERSION_ID < 80100) { $variable->setAccessible(true); }` on its own line at the given
/// indentation.
fn guard_statement<'a>(arena: &'a Arena, variable: Node<'a>, indent: &str) -> Option<Node<'a>> {
    let code =
        format!("\n{indent}if (PHP_VERSION_ID < 80100) {{\n{indent}    $__variable->setAccessible(true);\n{indent}}}");
    let parsed = statements(arena, &code, HashMap::from([("variable", variable)]))?;
    if parsed.len() != 1 {
        return None;
    }
    parsed.into_iter().next()
}

fn is_set_accessible_call(statement: Option<&Node<'_>>) -> bool {
    let Some(Node::StmtExpression(expression)) = statement else {
        return false;
    };
    let Some(Node::ExprMethodCall(call)) = expression.expr.as_ref() else {
        return false;
    };
    identifier_name(call.method.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("setAccessible"))
}

/// Matches the guard this rule writes.
fn is_guarded_set_accessible_call(statement: Option<&Node<'_>>) -> bool {
    let Some(Node::StmtIf(if_statement)) = statement else {
        return false;
    };
    if if_statement.else_if.as_ref().is_some_and(|else_if| !else_if.is_empty()) || if_statement.r#else.is_some() {
        return false;
    }
    let Some(Node::ExprBinarySmaller(condition)) = if_statement.cond.as_ref() else {
        return false;
    };
    if condition.left.as_ref().map(token_text).as_deref() != Some("PHP_VERSION_ID")
        || condition.right.as_ref().map(token_text).as_deref() != Some("80100")
    {
        return false;
    }
    let Some(Node::StmtStmtList(body)) = if_statement.stmt.as_ref() else {
        return false;
    };
    matches!(body.stmts.as_deref(), Some([only]) if is_set_accessible_call(Some(only)))
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeSetAccessibleReflectionProperty;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(
            &DowngradeSetAccessibleReflectionProperty::default(),
            Version::new(8, 1),
            source,
            expected,
        );
    }

    #[test]
    fn guards_an_assigned_reflection_property() {
        check(
            "<?php
function run($object)
{
    $reflectionProperty = new \\ReflectionProperty($object, 'bar');

    return $reflectionProperty->getValue($object);
}",
            "<?php
function run($object)
{
    $reflectionProperty = new \\ReflectionProperty($object, 'bar');
    if (PHP_VERSION_ID < 80100) {
        $reflectionProperty->setAccessible(true);
    }

    return $reflectionProperty->getValue($object);
}",
        );
    }

    #[test]
    fn assigns_a_returned_reflection_method_first() {
        check(
            "<?php
function run($object)
{
    return new \\ReflectionMethod($object, 'bar');
}",
            "<?php
function run($object)
{
    $reflection = new \\ReflectionMethod($object, 'bar');
    if (PHP_VERSION_ID < 80100) {
        $reflection->setAccessible(true);
    }
    return $reflection;
}",
        );
    }

    #[test]
    fn guards_each_property_of_a_reflection_object_loop() {
        check(
            "<?php
function run($object)
{
    $reflectionObject = new \\ReflectionObject($object);
    foreach ($reflectionObject->getProperties() as $reflectionProperty) {
        echo $reflectionProperty->getValue($object);
    }
}",
            "<?php
function run($object)
{
    $reflectionObject = new \\ReflectionObject($object);
    foreach ($reflectionObject->getProperties() as $reflectionProperty) {
        if (PHP_VERSION_ID < 80100) {
            $reflectionProperty->setAccessible(true);
        }
        echo $reflectionProperty->getValue($object);
    }
}",
        );
    }

    #[test]
    fn skips_a_reflection_already_made_accessible() {
        check(
            "<?php
function run($object)
{
    $reflectionProperty = new \\ReflectionProperty($object, 'bar');
    $reflectionProperty->setAccessible(true);
}",
            "<?php
function run($object)
{
    $reflectionProperty = new \\ReflectionProperty($object, 'bar');
    $reflectionProperty->setAccessible(true);
}",
        );
    }

    #[test]
    fn skips_get_properties_on_an_unknown_object() {
        check(
            "<?php foreach ($collection->getProperties() as $property) { echo $property; }",
            "<?php foreach ($collection->getProperties() as $property) { echo $property; }",
        );
    }

    #[test]
    fn skips_a_return_when_reflection_is_already_taken() {
        check(
            "<?php
function run($object, $reflection)
{
    return new \\ReflectionMethod($object, 'bar');
}",
            "<?php
function run($object, $reflection)
{
    return new \\ReflectionMethod($object, 'bar');
}",
        );
    }
}
