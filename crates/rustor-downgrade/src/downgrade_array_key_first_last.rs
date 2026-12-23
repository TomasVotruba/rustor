//! Replaces `array_key_first($items)` and `array_key_last($items)`, which PHP
//! 7.3 added, with `key()` after `reset()` or `end()` moved the internal
//! pointer; after `array_key_last()` a `reset()` puts the pointer back. A call
//! or cast argument is first stored in a new variable.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Arena, Node, Vec};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::{
    counted_name, is_function_like, node_id, place_before, statements_after, take_close_tag, top_expressions_mut,
};
use rustor_base::rule::internal::funccall::{self, named, single_name_part};
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{indentation, inspect, inspect_mut, rewrite_statements};
use rustor_base::rule::internal::sideeffect;
use rustor_base::rule::internal::snippet::{self, parse_expression, parse_statements};
use rustor_base::rule::internal::tokens;

/// Functions that read or move the internal pointer of their argument.
const POINTER_FUNCTIONS: &[&str] = &["reset", "end", "current", "pos", "key", "next", "prev", "each"];

/// Downgrades `array_key_first()` and `array_key_last()`.
#[derive(Default)]
pub struct DowngradeArrayKeyFirstLast;

/// What one function body, or the file's top-level code, uses.
#[derive(Default)]
struct Scope {
    variables: HashSet<String>,
    /// The printed arguments of the pointer functions
    pointer_arguments: HashSet<String>,
}

/// The scopes of a file and the scope every node belongs to, by node id.
#[derive(Default)]
struct Scopes {
    scopes: std::vec::Vec<Scope>,
    owners: HashMap<usize, usize>,
}

impl Rule for DowngradeArrayKeyFirstLast {
    fn name(&self) -> &'static str {
        "downgrade-array-key-first-last"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["array_key_first", "array_key_last"]
    }

    /// Moving the pointer is unsafe when the code reads it, so an array the
    /// same function passes to a pointer function is left alone, as is a call
    /// in a loop condition, evaluated more than once.
    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut scopes = Scopes::default();
        scopes.scopes.push(Scope::default());
        collect_scope(root, 0, &mut scopes);
        let mut changed = false;
        rewrite_statements(root, &mut |statements| {
            let original = std::mem::replace(statements, Vec::new_in(arena));
            for statement in original {
                match rewrite(arena, statement, &mut scopes, &mut changed) {
                    Ok(replacement) => statements.extend(replacement),
                    Err(statement) => statements.push(statement),
                }
            }
        });
        changed
    }
}

/// Records the variables and pointer reads of each function body, and the
/// scope every node belongs to.
fn collect_scope(root: &Node<'_>, current: usize, scopes: &mut Scopes) {
    inspect(root, &mut |node| {
        if !std::ptr::eq(node, root) && is_function_like(node) {
            scopes.scopes.push(Scope::default());
            let nested = scopes.scopes.len() - 1;
            collect_scope(node, nested, scopes);
            return false;
        }
        scopes.owners.insert(node_id(node), current);
        let scope = &mut scopes.scopes[current];
        match node {
            Node::ExprVariable(variable) => {
                if let Some(name) = identifier_name(variable.name.as_ref()) {
                    scope
                        .variables
                        .insert(format!("${}", name.strip_prefix('$').unwrap_or(name)));
                }
            }
            Node::ExprFunctionCall(call) => {
                if let Some(part) = single_name_part(call.function.as_ref())
                    && is_pointer_function(text(part.value))
                    && let Some(Node::Argument(argument)) = call.args.as_deref().and_then(<[Node<'_>]>::first)
                    && let Some(expr) = &argument.expr
                {
                    scope.pointer_arguments.insert(snippet::print(expr));
                }
            }
            _ => {}
        }
        true
    });
}

fn is_pointer_function(name: &str) -> bool {
    POINTER_FUNCTIONS
        .iter()
        .any(|pointer_function| name.eq_ignore_ascii_case(pointer_function))
}

/// How the argument reaches `reset()` or `end()`.
enum Temporary {
    /// The argument cannot be stored under a name.
    Unnamed,
    /// The argument goes in as is.
    Direct,
    /// The argument is first stored in a variable named after this.
    Named(String),
}

/// What the immutable pass found in a statement.
struct Plan {
    call_id: usize,
    last: bool,
    array: String,
    temporary: Temporary,
    writable: bool,
    side_effect_free: bool,
}

fn plan(statement: &Node<'_>) -> Option<Plan> {
    let expressions: std::vec::Vec<&Node<'_>> = match statement {
        Node::StmtExpression(typed) => typed.expr.iter().collect(),
        Node::StmtReturn(typed) => typed.expr.iter().collect(),
        Node::StmtEcho(typed) => typed.exprs.iter().flatten().collect(),
        Node::StmtIf(typed) => {
            if !matches!(typed.stmt, Some(Node::StmtStmtList(_))) {
                return None;
            }
            typed.cond.iter().collect()
        }
        _ => return None,
    };
    let (call, last) = sole_call(&expressions)?;
    let Node::ExprFunctionCall(function_call) = call else {
        return None;
    };
    let Some([Node::Argument(argument)]) = function_call.args.as_deref() else {
        return None;
    };
    let argument = argument.expr.as_ref()?;
    Some(Plan {
        call_id: node_id(call),
        last,
        array: snippet::print(argument),
        temporary: temporary_name(argument),
        writable: is_writable(argument),
        side_effect_free: sideeffect::free(argument),
    })
}

fn rewrite<'a>(
    arena: &'a Arena,
    mut statement: Node<'a>,
    scopes: &mut Scopes,
    changed: &mut bool,
) -> Result<std::vec::Vec<Node<'a>>, Node<'a>> {
    let Some(plan) = plan(&statement) else {
        return Err(statement);
    };
    let Some(&scope_index) = scopes.owners.get(&node_id(&statement)) else {
        return Err(statement);
    };
    let scope = &mut scopes.scopes[scope_index];
    let mut array = plan.array.clone();
    let mut assignment = String::new();
    match &plan.temporary {
        Temporary::Unnamed => return Err(statement),
        Temporary::Named(temporary) => {
            let variable = counted_name(temporary, &scope.variables);
            scope.variables.insert(variable.clone());
            assignment = format!("{variable} = {array};");
            array = variable;
        }
        Temporary::Direct => {
            if !plan.writable || !plan.side_effect_free || scope.pointer_arguments.contains(&array) {
                return Err(statement);
            }
        }
    }

    let indent = indentation(&statement);
    let position = if plan.last { "end" } else { "reset" };
    let mut code = format!("{position}({array});");
    if let Node::StmtIf(if_statement) = &statement
        && matches!(if_statement.cond, Some(Node::ExprBinaryBooleanOr(_)))
    {
        code = format!("if (is_array({array})) {{\n{indent}    {code}\n{indent}}}");
    }
    if !assignment.is_empty() {
        code = format!("{assignment}\n{indent}{code}");
    }
    let Some(mut before) = parse_statements(arena, &code) else {
        return Err(statement);
    };
    if !place_before(arena, &statement, &mut before, &indent) {
        return Err(statement);
    }
    let variable = if assignment.is_empty() {
        None
    } else {
        parse_expression(arena, &array)
    };
    *changed = true;
    rename_call(arena, &mut statement, plan.call_id, variable);

    let mut result: std::vec::Vec<Node<'a>> = before.into_iter().collect();
    if !plan.last {
        result.push(statement);
        return Ok(result);
    }
    match &mut statement {
        Node::StmtIf(if_statement) => {
            let Some(Node::StmtStmtList(body)) = &mut if_statement.stmt else {
                return Err(statement);
            };
            let body_indent = match body.stmts.as_deref().and_then(<[Node<'_>]>::first) {
                Some(first) => indentation(first),
                None => format!("{indent}    "),
            };
            let Some(mut reset) = statements_after(arena, &format!("reset({array});"), &body_indent) else {
                return Err(statement);
            };
            reset.extend(body.stmts.take().into_iter().flatten());
            body.stmts = Some(reset);
            result.push(statement);
        }
        Node::StmtReturn(_) => result.push(statement),
        _ => {
            let Some(mut reset) = statements_after(arena, &format!("reset({array});"), &indent) else {
                return Err(statement);
            };
            if let Node::StmtExpression(expression) = &mut statement {
                let tail = take_close_tag(arena, expression);
                if !tail.is_empty()
                    && let Some(Node::StmtExpression(reset_statement)) = reset.first_mut()
                    && let Some(semicolon) = reset_statement.semi_colon_tkn
                {
                    let value = format!("{}{tail}", text(semicolon.value));
                    reset_statement.semi_colon_tkn = Some(tokens::with_value(arena, semicolon, &value));
                }
            }
            result.push(statement);
            result.extend(reset);
        }
    }
    Ok(result)
}

/// Renames the call to `key()`, its argument swapped for the variable when one
/// was stored.
fn rename_call<'a>(arena: &'a Arena, statement: &mut Node<'a>, call_id: usize, variable: Option<Node<'a>>) {
    let mut variable = variable;
    for expression in top_expressions_mut(statement) {
        inspect_mut(expression, &mut |node| {
            if node_id(node) != call_id {
                return true;
            }
            if let Node::ExprFunctionCall(call) = node {
                if let Some(variable) = variable.take()
                    && let Some([Node::Argument(argument)]) = call.args.as_deref_mut()
                    && let Some(old) = &argument.expr
                {
                    argument.expr = Some(snippet::replacement(arena, variable, old));
                }
                funccall::rename(arena, call, "key");
            }
            false
        });
    }
}

/// The one `array_key_first()` or `array_key_last()` call evaluated directly
/// by the expressions, outside a nested function, and whether it is the last.
fn sole_call<'t, 'a>(expressions: &[&'t Node<'a>]) -> Option<(&'t Node<'a>, bool)> {
    let mut found = std::vec::Vec::new();
    for expression in expressions {
        inspect(expression, &mut |node| {
            if is_function_like(node) {
                return false;
            }
            if named(node, "array_key_first", 1).is_some() || named(node, "array_key_last", 1).is_some() {
                found.push(node);
            }
            true
        });
    }
    let [call] = found.as_slice() else {
        return None;
    };
    let Node::ExprFunctionCall(function_call) = call else {
        return None;
    };
    let last = single_name_part(function_call.function.as_ref())
        .is_some_and(|part| text(part.value).eq_ignore_ascii_case("array_key_last"));
    Some((call, last))
}

/// Names the variable a call or array cast argument is stored in, after the
/// called function or method, or the cast's property or variable.
fn temporary_name(argument: &Node<'_>) -> Temporary {
    match argument {
        Node::ExprCastArray(cast) => {
            let mut inner = cast.expr.as_ref();
            while let Some(Node::ExprCastArray(nested)) = inner {
                inner = nested.expr.as_ref();
            }
            let name = match inner {
                Some(Node::ExprVariable(named)) => named.name.as_ref(),
                Some(Node::ExprPropertyFetch(named)) => named.prop.as_ref(),
                Some(Node::ExprMethodCall(named)) => named.method.as_ref(),
                Some(Node::ExprStaticCall(named)) => named.call.as_ref(),
                _ => return Temporary::Unnamed,
            };
            match plain_identifier(name) {
                Some(name) => Temporary::Named(name),
                None => Temporary::Unnamed,
            }
        }
        Node::ExprFunctionCall(call) => match single_name_part(call.function.as_ref()) {
            Some(part) => Temporary::Named(text(part.value).to_string()),
            None => Temporary::Named("array".to_string()),
        },
        Node::ExprMethodCall(call) => or_array(plain_identifier(call.method.as_ref())),
        Node::ExprNullsafeMethodCall(call) => or_array(plain_identifier(call.method.as_ref())),
        Node::ExprStaticCall(call) => or_array(plain_identifier(call.call.as_ref())),
        _ => Temporary::Direct,
    }
}

fn or_array(name: Option<String>) -> Temporary {
    Temporary::Named(name.unwrap_or_else(|| "array".to_string()))
}

fn plain_identifier(node: Option<&Node<'_>>) -> Option<String> {
    identifier_name(node).map(|name| name.strip_prefix('$').unwrap_or(name).to_string())
}

/// Whether `reset()` and `end()` can take the argument by reference.
fn is_writable(argument: &Node<'_>) -> bool {
    matches!(
        argument,
        Node::ExprVariable(_) | Node::ExprPropertyFetch(_) | Node::ExprArrayDimFetch(_)
    )
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeArrayKeyFirstLast;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradeArrayKeyFirstLast, Version::new(8, 4), source, expected);
    }

    #[test]
    fn replaces_array_key_first() {
        check(
            "<?php
function run($items)
{
    $firstItemKey = array_key_first($items);
}",
            "<?php
function run($items)
{
    reset($items);
    $firstItemKey = key($items);
}",
        );
    }

    #[test]
    fn resets_after_array_key_last() {
        check(
            "<?php
function run($items)
{
    $lastItemKey = array_key_last($items);
}",
            "<?php
function run($items)
{
    end($items);
    $lastItemKey = key($items);
    reset($items);
}",
        );
    }

    #[test]
    fn stores_a_method_call_result_first() {
        check(
            "<?php
function run($node)
{
    $firstItemKey = array_key_first($node->getArgs());
}",
            "<?php
function run($node)
{
    $getArgs = $node->getArgs();
    reset($getArgs);
    $firstItemKey = key($getArgs);
}",
        );
    }

    #[test]
    fn numbers_a_temporary_name_already_used() {
        check(
            "<?php
function run($node, $getArgs)
{
    return array_key_last($node->getArgs());
}",
            "<?php
function run($node, $getArgs)
{
    $getArgs2 = $node->getArgs();
    end($getArgs2);
    return key($getArgs2);
}",
        );
    }

    #[test]
    fn resets_inside_the_if_body() {
        check(
            "<?php
function run($items)
{
    if (array_key_last($items)) {
        return true;
    }
}",
            "<?php
function run($items)
{
    end($items);
    if (key($items)) {
        reset($items);
        return true;
    }
}",
        );
    }

    #[test]
    fn leaves_an_array_whose_pointer_the_function_reads_alone() {
        let source = "<?php
function run($items)
{
    $first = array_key_first($items);
    next($items);
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_loop_condition_alone() {
        let source = "<?php
function run($items)
{
    while (array_key_last($items) > 1) {
        array_pop($items);
    }
}";
        check(source, source);
    }
}
