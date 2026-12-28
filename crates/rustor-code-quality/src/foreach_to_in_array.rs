//! Replaces a loop that only looks for one value and returns a bool, followed
//! by the opposite bool return, with `return in_array($value, $items, true);`.
//! A loose `==` leaves the strict flag off, and a loop returning false negates
//! the call. The iterated variable must provably be an array: a parameter
//! typed `array`, or a local only ever assigned array literals.

use std::collections::HashMap;

use php_parser::ast::{
    Arena, Argument, ExprBooleanNot, ExprConstFetch, ExprFunctionCall, IntoNode, Name, Node, StmtForeach, StmtReturn,
    Vec,
};
use php_parser::token::{Token, TokenId};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::arrayvariable;
use rustor_base::rule::internal::blankline;
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::keptcomments;
use rustor_base::rule::internal::methodreturn::type_text;
use rustor_base::rule::internal::nodeutil::{identifier_name, name_part};
use rustor_base::rule::internal::nodewalk::{self, set_leading_trivia};
use rustor_base::rule::internal::tokens;

/// Replaces a value-searching foreach with in_array().
#[derive(Default)]
pub struct ForeachToInArray;

impl ForeachToInArray {
    pub fn new() -> Self {
        ForeachToInArray
    }
}

/// How an eligible loop becomes a return.
#[derive(Clone, Copy)]
struct Plan {
    needle_is_left: bool,
    strict: bool,
    negate: bool,
}

impl Rule for ForeachToInArray {
    fn name(&self) -> &'static str {
        "foreach-to-in-array"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let plans = {
            let root: &Node<'a> = root;
            let mut enclosing = HashMap::new();
            collect_enclosing_functions(root, None, &mut enclosing);
            let mut plans = HashMap::new();
            nodewalk::inspect(root, &mut |node| {
                let statements = statements_of(node);
                for pair in statements.windows(2) {
                    let Node::StmtForeach(foreach) = &pair[0] else {
                        continue;
                    };
                    let key = address(foreach);
                    if let Some(function) = enclosing.get(&key)
                        && let Some(plan) = to_in_array(foreach, &pair[1], function)
                    {
                        plans.insert(key, plan);
                    }
                }
                true
            });
            plans
        };
        if plans.is_empty() {
            return false;
        }

        let arena = context.arena;
        let mut changed = false;
        nodewalk::rewrite_statements(root, &mut |statements| {
            let mut index = 0;
            while index + 1 < statements.len() {
                let plan = match &statements[index] {
                    Node::StmtForeach(foreach) => plans.get(&address(foreach)).copied(),
                    _ => None,
                };
                if let Some(plan) = plan {
                    let comments = folded_comments(arena, &statements[index], &statements[index + 1]);
                    let Node::StmtForeach(foreach) = &mut statements[index] else {
                        break;
                    };
                    // build_return may take parts of the foreach even when it gives up
                    changed = true;
                    if let Some(mut replacement) = build_return(arena, foreach, plan) {
                        keptcomments::append(arena, &mut replacement, &comments);
                        statements[index] = replacement;
                        statements.remove(index + 1);
                    }
                }
                index += 1;
            }
        });
        changed
    }
}

fn address(foreach: &StmtForeach<'_>) -> usize {
    foreach as *const StmtForeach<'_> as usize
}

/// The statement list a node holds, as the lists rewrite_statements hands
/// out.
fn statements_of<'t, 'a>(node: &'t Node<'a>) -> &'t [Node<'a>] {
    let statements = match node {
        Node::Root(n) => &n.stmts,
        Node::StmtCase(n) => &n.stmts,
        Node::StmtCatch(n) => &n.stmts,
        Node::StmtClass(n) => &n.stmts,
        Node::StmtDefault(n) => &n.stmts,
        Node::StmtFinally(n) => &n.stmts,
        Node::StmtFunction(n) => &n.stmts,
        Node::StmtEnum(n) => &n.stmts,
        Node::StmtInterface(n) => &n.stmts,
        Node::StmtNamespace(n) => &n.stmts,
        Node::StmtStmtList(n) => &n.stmts,
        Node::StmtTrait(n) => &n.stmts,
        Node::StmtTry(n) => &n.stmts,
        Node::ExprClosure(n) => &n.stmts,
        _ => return &[],
    };
    statements.as_deref().unwrap_or_default()
}

/// Maps every foreach to the function, method or closure whose body it sits
/// in.
fn collect_enclosing_functions<'t, 'a>(
    node: &'t Node<'a>,
    function: Option<&'t Node<'a>>,
    enclosing: &mut HashMap<usize, &'t Node<'a>>,
) {
    nodewalk::inspect(node, &mut |child| {
        if std::ptr::eq(child, node) {
            return true;
        }
        match child {
            Node::StmtFunction(_) | Node::StmtClassMethod(_) | Node::ExprClosure(_) | Node::ExprArrowFunction(_) => {
                collect_enclosing_functions(child, Some(child), enclosing);
                return false;
            }
            Node::StmtForeach(foreach) => {
                if let Some(function) = function {
                    enclosing.insert(address(foreach), function);
                }
            }
            _ => {}
        }
        true
    });
}

fn to_in_array<'a>(foreach: &StmtForeach<'a>, next: &Node<'a>, function: &Node<'_>) -> Option<Plan> {
    if foreach.key.is_some() || foreach.ampersand_tkn.is_some() || foreach.colon_tkn.is_some() {
        return None;
    }
    let item_name = variable_name(foreach.var.as_ref()?)?;

    let if_statement = only_statement(foreach.stmt.as_ref())?;
    let Node::StmtIf(if_node) = if_statement else {
        return None;
    };
    if if_node.colon_tkn.is_some()
        || !if_node.else_if.as_deref().unwrap_or_default().is_empty()
        || if_node.r#else.is_some()
    {
        return None;
    }
    let loop_return = bool_return(only_statement(if_node.stmt.as_ref()))?;
    let final_return = bool_return(Some(next))?;
    if loop_return == final_return {
        return None;
    }

    let (needle_is_left, strict) = searched_value(if_node.cond.as_ref()?, item_name)?;
    if !holds_array(foreach.expr.as_ref()?, function) || !only_used_in(item_name, foreach, function) {
        return None;
    }
    let merged = [if_statement, only_statement(if_node.stmt.as_ref())?, next];
    let removed = [foreach.stmt.as_ref()?, next];
    if !keptcomments::all_lead(&removed, &merged) {
        return None;
    }
    Some(Plan {
        needle_is_left,
        strict,
        negate: !loop_return,
    })
}

/// The comments inside the loop and above the return after it, which go above the new return.
fn folded_comments<'a>(arena: &'a Arena, foreach_node: &Node<'a>, next: &Node<'a>) -> std::vec::Vec<Token<'a>> {
    let Node::StmtForeach(foreach) = foreach_node else {
        return std::vec::Vec::new();
    };
    let mut merged = std::vec::Vec::new();
    if let Some(if_statement @ Node::StmtIf(if_node)) = only_statement(foreach.stmt.as_ref()) {
        merged.push(if_statement);
        merged.extend(only_statement(if_node.stmt.as_ref()));
    }
    merged.push(next);
    keptcomments::leading(arena, &merged, &nodewalk::indentation(foreach_node))
}

fn build_return<'a>(arena: &'a Arena, foreach: &mut StmtForeach<'a>, plan: Plan) -> Option<Node<'a>> {
    let if_node = match foreach.stmt.as_mut()? {
        Node::StmtStmtList(list) => list.stmts.as_mut()?.first_mut()?,
        statement => statement,
    };
    let Node::StmtIf(if_node) = if_node else {
        return None;
    };
    let (left, right) = match if_node.cond.as_mut()? {
        Node::ExprBinaryIdentical(comparison) => (&mut comparison.left, &mut comparison.right),
        Node::ExprBinaryEqual(comparison) => (&mut comparison.left, &mut comparison.right),
        _ => return None,
    };
    let mut needle = if plan.needle_is_left {
        left.take()?
    } else {
        right.take()?
    };
    set_leading_trivia(arena, &mut needle, None);
    let mut haystack = foreach.expr.take()?;
    set_leading_trivia(arena, &mut haystack, tokens::whitespace(arena, " "));

    let mut parts = Vec::new_in(arena);
    parts.push(name_part(arena, "in_array", None));
    let mut args = Vec::new_in(arena);
    let mut separators = Vec::new_in(arena);
    args.push(argument(arena, needle));
    args.push(argument(arena, haystack));
    separators.push(tokens::char_token(arena, b','));
    if plan.strict {
        let mut true_parts = Vec::new_in(arena);
        true_parts.push(name_part(arena, "true", tokens::whitespace(arena, " ")));
        let true_constant = ExprConstFetch {
            r#const: Some(
                Name {
                    parts: Some(true_parts),
                    ..Default::default()
                }
                .node(arena),
            ),
            ..Default::default()
        }
        .node(arena);
        args.push(argument(arena, true_constant));
        separators.push(tokens::char_token(arena, b','));
    }
    let call = ExprFunctionCall {
        function: Some(
            Name {
                parts: Some(parts),
                ..Default::default()
            }
            .node(arena),
        ),
        open_parenthesis_tkn: Some(tokens::char_token(arena, b'(')),
        args: Some(args),
        separator_tkns: Some(separators),
        close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
        ..Default::default()
    }
    .node(arena);

    let mut expr = if plan.negate {
        ExprBooleanNot {
            exclamation_tkn: Some(tokens::char_token(arena, b'!')),
            expr: Some(call),
            ..Default::default()
        }
        .node(arena)
    } else {
        call
    };
    set_leading_trivia(arena, &mut expr, tokens::whitespace(arena, " "));

    let return_trivia = foreach.foreach_tkn.and_then(|foreach_tkn| foreach_tkn.free_floating);
    let mut return_node = StmtReturn {
        return_tkn: Some(tokens::with_trivia(
            arena,
            tokens::token(arena, TokenId::T_RETURN, "return"),
            return_trivia,
        )),
        expr: Some(expr),
        semi_colon_tkn: Some(tokens::char_token(arena, b';')),
        ..Default::default()
    }
    .node(arena);
    // Rector prints the new return afresh, without the blank line before the loop
    blankline::collapse_before(arena, &mut return_node);
    Some(return_node)
}

fn argument<'a>(arena: &'a Arena, expr: Node<'a>) -> Node<'a> {
    Argument {
        expr: Some(expr),
        ..Default::default()
    }
    .node(arena)
}

/// Reads `$item === value` or `value == $item`: whether the value is the left
/// operand, and whether the comparison is strict.
fn searched_value(condition: &Node<'_>, item_name: &str) -> Option<(bool, bool)> {
    let (left, right, strict) = match condition {
        Node::ExprBinaryIdentical(comparison) => (comparison.left.as_ref()?, comparison.right.as_ref()?, true),
        Node::ExprBinaryEqual(comparison) => (comparison.left.as_ref()?, comparison.right.as_ref()?, false),
        _ => return None,
    };
    let (needle, needle_is_left) = if variable_name(right) == Some(item_name) {
        (left, true)
    } else if variable_name(left) == Some(item_name) {
        (right, false)
    } else {
        return None;
    };
    if count_variable(needle, item_name) != 0 {
        return None;
    }
    Some((needle_is_left, strict))
}

/// Whether the iterated expression is provably an array: a parameter typed
/// `array` or a local only ever assigned array literals, written no other
/// way in the function.
fn holds_array(expr: &Node<'_>, function: &Node<'_>) -> bool {
    let Some(name) = variable_name(expr) else {
        return false;
    };
    let (array_assigned, other_write) = arrayvariable::writes(function, name);
    if other_write {
        return false;
    }

    for parameter in parameters(function) {
        let Node::Parameter(parameter) = parameter else {
            continue;
        };
        if parameter.var.as_ref().and_then(variable_name) != Some(name) {
            continue;
        }
        return parameter
            .r#type
            .as_ref()
            .and_then(type_text)
            .is_some_and(|type_text| type_text.eq_ignore_ascii_case("array"))
            && parameter.variadic_tkn.is_none()
            && !parameter
                .default_value
                .as_ref()
                .is_some_and(|default| funccall::is_constant(default, "null"));
    }
    if let Node::ExprClosure(closure) = function
        && closure.uses.iter().flatten().any(|closure_use| {
            matches!(closure_use, Node::ExprClosureUse(closure_use)
                if closure_use.var.as_ref().and_then(variable_name) == Some(name))
        })
    {
        return false;
    }
    array_assigned
}

/// Whether the loop variable appears nowhere in the function outside the
/// loop.
fn only_used_in(name: &str, foreach: &StmtForeach<'_>, function: &Node<'_>) -> bool {
    let mut in_loop = 0;
    for child in [&foreach.expr, &foreach.key, &foreach.var, &foreach.stmt]
        .into_iter()
        .flatten()
    {
        in_loop += count_variable(child, name);
    }
    count_variable(function, name) == in_loop
}

fn count_variable(node: &Node<'_>, name: &str) -> usize {
    let mut count = 0;
    nodewalk::inspect(node, &mut |child| {
        if variable_name(child) == Some(name) {
            count += 1;
        }
        true
    });
    count
}

fn parameters<'t, 'a>(function: &'t Node<'a>) -> &'t [Node<'a>] {
    let params = match function {
        Node::StmtFunction(node) => &node.params,
        Node::StmtClassMethod(node) => &node.params,
        Node::ExprClosure(node) => &node.params,
        Node::ExprArrowFunction(node) => &node.params,
        _ => return &[],
    };
    params.as_deref().unwrap_or_default()
}

/// Unwraps a block holding a single statement.
fn only_statement<'t, 'a>(node: Option<&'t Node<'a>>) -> Option<&'t Node<'a>> {
    match node? {
        Node::StmtStmtList(list) => match list.stmts.as_deref().unwrap_or_default() {
            [only] => Some(only),
            _ => None,
        },
        node => Some(node),
    }
}

/// Reads `return true;` or `return false;`.
fn bool_return(node: Option<&Node<'_>>) -> Option<bool> {
    let Some(Node::StmtReturn(return_node)) = node else {
        return None;
    };
    let expr = return_node.expr.as_ref()?;
    if funccall::is_constant(expr, "true") {
        return Some(true);
    }
    if funccall::is_constant(expr, "false") {
        return Some(false);
    }
    None
}

fn variable_name<'a>(node: &Node<'a>) -> Option<&'a str> {
    let Node::ExprVariable(variable) = node else {
        return None;
    };
    identifier_name(variable.name.as_ref())
}

#[cfg(test)]
mod tests {
    use super::ForeachToInArray;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&ForeachToInArray::new(), source, expected);
    }

    #[test]
    fn keeps_the_comments_of_the_loop_and_the_return() {
        check(
            r#"<?php
function run(array $items)
{
    // look it up
    foreach ($items as $item) {
        // some comment
        if ($item == 'something') {
            return true;
        }
    }

    // nothing found
    return false;
}"#,
            r#"<?php
function run(array $items)
{
    // look it up
    // some comment
    // nothing found
    return in_array('something', $items);
}"#,
        );
    }

    #[test]
    fn searches_a_typed_array_parameter_loosely() {
        check(
            r#"<?php
function run(array $items)
{
    foreach ($items as $item) {
        if ($item == 'something') {
            return true;
        }
    }

    return false;
}"#,
            r#"<?php
function run(array $items)
{
    return in_array('something', $items);
}"#,
        );
    }

    #[test]
    fn searches_strictly_and_negates_a_loop_returning_false() {
        check(
            r#"<?php
function run(array $items)
{
    foreach ($items as $item) {
        if ('something' === $item) {
            return false;
        }
    }

    return true;
}"#,
            r#"<?php
function run(array $items)
{
    return !in_array('something', $items, true);
}"#,
        );
    }

    #[test]
    fn searches_a_local_assigned_only_array_literals() {
        check(
            r#"<?php
function run($needle)
{
    $items = ['a', 'b'];

    foreach ($items as $item) {
        if ($item === $needle) {
            return true;
        }
    }

    return false;
}"#,
            r#"<?php
function run($needle)
{
    $items = ['a', 'b'];
    return in_array($needle, $items, true);
}"#,
        );
    }

    #[test]
    fn keeps_an_untyped_parameter_that_may_be_a_traversable() {
        let source = r#"<?php
function run($items)
{
    foreach ($items as $item) {
        if ($item === 'a') {
            return true;
        }
    }

    return false;
}"#;
        check(source, source);
    }

    #[test]
    fn keeps_a_nullable_array_parameter() {
        let source = r#"<?php
function run(array $items = null)
{
    foreach ($items as $item) {
        if ($item === 'a') {
            return true;
        }
    }

    return false;
}"#;
        check(source, source);
    }

    #[test]
    fn keeps_an_array_parameter_overwritten_in_the_body() {
        let source = r#"<?php
function run(array $items)
{
    $items = load();

    foreach ($items as $item) {
        if ($item === 'a') {
            return true;
        }
    }

    return false;
}"#;
        check(source, source);
    }

    #[test]
    fn rewrites_a_searched_value_that_calls_a_method() {
        check(
            r#"<?php
function run(array $items)
{
    foreach ($items as $item) {
        if ($item === $this->expected()) {
            return true;
        }
    }

    return false;
}"#,
            r#"<?php
function run(array $items)
{
    return in_array($this->expected(), $items, true);
}"#,
        );
    }

    #[test]
    fn keeps_a_searched_value_that_reads_the_loop_variable() {
        let source = r#"<?php
function run(array $items)
{
    foreach ($items as $item) {
        if ($item === strtolower($item)) {
            return true;
        }
    }

    return false;
}"#;
        check(source, source);
    }

    #[test]
    fn keeps_the_same_bool_returned_on_both_paths() {
        let source = r#"<?php
function run(array $items)
{
    foreach ($items as $item) {
        if ($item === 'a') {
            return true;
        }
    }

    return true;
}"#;
        check(source, source);
    }

    #[test]
    fn keeps_a_non_bool_final_return() {
        let source = r#"<?php
function run(array $items)
{
    foreach ($items as $item) {
        if ($item === 'a') {
            return true;
        }
    }

    return $default;
}"#;
        check(source, source);
    }
}
