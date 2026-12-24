//! Rewrites a `match` expression, which PHP 8.0 introduced, into a `switch`. A
//! match assigned, returned, echoed or standing alone becomes a switch in its
//! statement's place; a match passed as an argument or listed in an array
//! becomes an immediately invoked closure holding the switch; an arrow function
//! returning a match becomes a closure.
//!
//! As in Rector, the switch compares loosely where match compared strictly, and
//! an unmatched value falls through instead of throwing UnhandledMatchError.
//! A comment in front of an arm, or closing the line before it, goes above the
//! arm's first `case`. Unlike Rector, which would lose it, it leaves a match with
//! a comment anywhere else: on the match itself, inside an arm, between the
//! conditions of an arm or after the last arm. It also leaves a match with a
//! comment of several lines in front of an arm.

use std::collections::HashSet;

use php_parser::ast::{Arena, ExprArrowFunction, ExprMatch, MatchArm, Node, Vec};
use php_parser::token::{Token, TokenId};
use php_parser::visitor::walk_mut::for_each_child_mut;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::is_first_class_callable;
use rustor_base::rule::internal::downgrade::{line_indentation, node_id, use_variables, uses_variable, variable};
use rustor_base::rule::internal::nodewalk::{
    comment_text, indentation, leading_token, rewrite_statements, set_leading_trivia, token_comments,
};
use rustor_base::rule::internal::snippet::{parse_expression, parse_statements, print};
use rustor_base::rule::internal::tokens;

/// Stands in for each arm's value while the expression around the match is
/// printed.
const ARM_MARKER: &str = "\u{0}match-arm\u{0}";

/// Turns match expressions into switch statements.
#[derive(Default)]
pub struct DowngradeMatchToSwitch;

/// What each switch case does with its arm's value.
#[derive(Clone, Copy)]
enum ArmMode {
    Return,
    Assign,
    Echo,
    Discard,
}

impl Rule for DowngradeMatchToSwitch {
    fn name(&self) -> &'static str {
        "downgrade-match-to-switch"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["match"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let match_name_taken = uses_variable(root, "$match");
        let mut changed = false;
        rewrite_statements(root, &mut |statements| {
            let original = std::mem::replace(statements, Vec::new_in(arena));
            for statement in original {
                statements.extend(downgrade_statement(arena, statement, match_name_taken, &mut changed));
            }
        });
        changed
    }
}

/// The statements replacing one holding a match, the statement itself when
/// left alone or changed in place; sets `any_changed` when it changed anything.
fn downgrade_statement<'a>(
    arena: &'a Arena,
    mut statement: Node<'a>,
    match_name_taken: bool,
    any_changed: &mut bool,
) -> std::vec::Vec<Node<'a>> {
    let indent = indentation(&statement);
    if matches!(statement, Node::StmtExpression(_))
        && let Some(mut statements) = dim_fetch_match(arena, &mut statement, &indent, match_name_taken)
    {
        *any_changed = true;
        statements.push(statement);
        return statements;
    }
    let expressions: std::vec::Vec<&mut Node<'a>> = match &mut statement {
        Node::StmtExpression(typed) => typed.expr.iter_mut().collect(),
        Node::StmtReturn(typed) => typed.expr.iter_mut().collect(),
        Node::StmtEcho(typed) => typed.exprs.iter_mut().flatten().collect(),
        _ => return vec![statement],
    };
    if expressions.is_empty() {
        return vec![statement];
    }

    let mut changed = false;
    let mut found: Option<(usize, bool)> = None;
    for expression in expressions {
        let (inline_changed, matched) = inline(arena, expression, &indent);
        if inline_changed {
            changed = true;
        } else if found.is_none() {
            found = matched;
        }
    }
    if changed {
        *any_changed = true;
        return vec![statement];
    }
    let Some((match_id, false)) = found else {
        return vec![statement];
    };
    if is_first_class_callable_statement(&statement) {
        return vec![statement];
    }
    // the switch may take the match out of a binary operation even when it fails
    *any_changed = true;
    match switch_statement(arena, &mut statement, match_id, &indent) {
        Some(statements) => statements,
        None => vec![statement],
    }
}

/// Whether the statement creates a first-class callable, such as `(match (...) {...})->run(...);`.
fn is_first_class_callable_statement(statement: &Node<'_>) -> bool {
    let Node::StmtExpression(typed) = statement else {
        return false;
    };
    let arguments = match typed.expr.as_ref() {
        Some(Node::ExprFunctionCall(call)) => call.args.as_deref(),
        Some(Node::ExprMethodCall(call)) => call.args.as_deref(),
        Some(Node::ExprNullsafeMethodCall(call)) => call.args.as_deref(),
        Some(Node::ExprStaticCall(call)) => call.args.as_deref(),
        _ => return false,
    };
    is_first_class_callable(arguments.unwrap_or_default())
}

/// The walk state of [`inline`]: whether a match or an arrow function was
/// rewritten, and the first match met otherwise, with whether it carries
/// comments the switch has no place for.
struct Inline {
    changed: bool,
    found: Option<(usize, bool)>,
}

/// Rewrites the matches an expression passes as an argument or lists in an
/// array, and the arrow functions returning a match, reporting whether it did;
/// otherwise reports the first match it meets in the statement's own scope.
fn inline<'a>(arena: &'a Arena, expression: &mut Node<'a>, indent: &str) -> (bool, Option<(usize, bool)>) {
    if let Node::ExprArrowFunction(arrow) = expression
        && matches!(arrow.expr, Some(Node::ExprMatch(_)))
    {
        if let Some(closure) = closure_from_arrow(arena, arrow, indent) {
            let closure = with_leading_of(arena, closure, expression);
            *expression = closure;
            return (true, None);
        }
        return (false, None);
    }
    let mut state = Inline {
        changed: false,
        found: None,
    };
    // the expression sits in a statement of its own
    visit_slot(arena, expression, false, true, indent, &mut state);
    (state.changed, state.found)
}

fn visit_slot<'a>(
    arena: &'a Arena,
    child: &mut Node<'a>,
    parent_is_argument_or_item: bool,
    parent_holds_arrow: bool,
    line_indent: &str,
    state: &mut Inline,
) {
    if state.found.is_some() {
        return;
    }
    let child_indent = line_indentation(child).unwrap_or_else(|| line_indent.to_string());
    match child {
        Node::ExprMatch(_) => {
            let has_comments = loses_comment(child);
            if parent_is_argument_or_item
                && !has_comments
                && let Some(closure) = invoked_closure(arena, child, &child_indent)
            {
                let closure = with_leading_of(arena, closure, child);
                state.changed = true;
                *child = closure;
                return;
            }
            state.found = Some((node_id(child), has_comments));
            return;
        }
        Node::ExprArrowFunction(typed) => {
            if matches!(typed.expr, Some(Node::ExprMatch(_)))
                && parent_holds_arrow
                && let Some(closure) = closure_from_arrow(arena, typed, &child_indent)
            {
                let closure = with_leading_of(arena, closure, child);
                state.changed = true;
                *child = closure;
            }
            return;
        }
        Node::ExprClosure(_) | Node::StmtClass(_) | Node::StmtFunction(_) => return,
        _ => {}
    }
    let is_argument_or_item = matches!(child, Node::Argument(_) | Node::ExprArrayItem(_));
    let holds_arrow = matches!(
        child,
        Node::Argument(_) | Node::ExprAssign(_) | Node::ExprBrackets(_) | Node::StmtExpression(_)
    );
    for_each_child_mut(child, &mut |grandchild| {
        visit_slot(
            arena,
            grandchild,
            is_argument_or_item,
            holds_arrow,
            &child_indent,
            state,
        );
    });
}

/// Builds `(function () use (...) { switch ... })()` returning each arm's
/// value.
fn invoked_closure<'a>(arena: &'a Arena, node: &Node<'a>, indent: &str) -> Option<Node<'a>> {
    let Node::ExprMatch(matched) = node else {
        return None;
    };
    let unit = indent_unit(indent);
    let switch = switch_source(matched, &format!("{indent}{unit}"), ArmMode::Return, "")?;
    let uses = use_variables(&[node], &HashSet::new());
    parse_expression(
        arena,
        &format!("(function () {}{{{switch}\n{indent}}})()", use_clause(&uses)),
    )
}

/// Builds the closure an arrow function returning a match becomes, its body
/// the switch returning each arm's value.
fn closure_from_arrow<'a>(arena: &'a Arena, arrow: &ExprArrowFunction<'a>, indent: &str) -> Option<Node<'a>> {
    let Some(match_node @ Node::ExprMatch(matched)) = arrow.expr.as_ref() else {
        return None;
    };
    let has_attributes = arrow.attr_groups.as_ref().is_some_and(|groups| !groups.is_empty());
    if loses_comment(match_node) || arrow.ampersand_tkn.is_some() || has_attributes {
        return None;
    }
    let unit = indent_unit(indent);
    let switch = switch_source(matched, &format!("{indent}{unit}"), ArmMode::Return, "")?;
    let mut parameters = std::vec::Vec::new();
    let mut excluded = HashSet::new();
    for parameter in arrow.params.iter().flatten() {
        let Node::Parameter(typed) = parameter else {
            return None;
        };
        if let Some(var @ Node::ExprVariable(_)) = typed.var.as_ref() {
            excluded.insert(print(var));
        }
        parameters.push(print(parameter));
    }
    let mut source = String::new();
    if arrow.static_tkn.is_some() {
        source.push_str("static ");
    }
    source.push_str(&format!("function ({})", parameters.join(", ")));
    if let Some(return_type) = arrow.return_type.as_ref() {
        source.push_str(&format!(": {}", print(return_type)));
    }
    source.push(' ');
    source.push_str(&use_clause(&use_variables(&[match_node], &excluded)));
    source.push_str(&format!("{{{switch}\n{indent}}}"));
    parse_expression(arena, &source)
}

fn use_clause(uses: &[String]) -> String {
    if uses.is_empty() {
        return String::new();
    }
    format!("use ({}) ", uses.join(", "))
}

/// Hands a parsed replacement the replaced node's leading trivia.
fn with_leading_of<'a>(arena: &'a Arena, mut expression: Node<'a>, replaced: &Node<'a>) -> Node<'a> {
    if let Some(from) = leading_token(replaced)
        && leading_token(&expression).is_some()
    {
        set_leading_trivia(arena, &mut expression, from.free_floating);
    }
    expression
}

/// Turns a statement holding a match into a switch that does the statement's
/// work in every case.
fn switch_statement<'a>(
    arena: &'a Arena,
    statement: &mut Node<'a>,
    match_id: usize,
    indent: &str,
) -> Option<std::vec::Vec<Node<'a>>> {
    let is_match = |node: &Option<Node<'_>>| node.as_ref().is_some_and(|node| node_id(node) == match_id);
    let source = match &mut *statement {
        Node::StmtReturn(typed) => {
            if is_match(&typed.expr) {
                switch_source(expr_match(typed.expr.as_ref())?, indent, ArmMode::Return, "")
            } else {
                nested_switch_source(arena, typed.expr.as_mut()?, match_id, indent, "return ", "")
            }
        }
        Node::StmtEcho(typed) => match typed.exprs.as_deref() {
            Some([only]) if node_id(only) == match_id => {
                switch_source(expr_match(Some(only))?, indent, ArmMode::Echo, "")
            }
            _ => None,
        },
        Node::StmtExpression(typed) => {
            if is_match(&typed.expr) {
                switch_source(expr_match(typed.expr.as_ref())?, indent, ArmMode::Discard, "")
            } else if let Some(Node::ExprAssign(assign)) = typed.expr.as_ref()
                && is_match(&assign.expr)
            {
                let target = assign.var.as_ref().map(print).unwrap_or_default();
                switch_source(expr_match(assign.expr.as_ref())?, indent, ArmMode::Assign, &target)
            } else {
                nested_switch_source(arena, typed.expr.as_mut()?, match_id, indent, "", "\nbreak;")
            }
        }
        _ => None,
    }?;
    parse_replacing(arena, statement, &source)
}

fn expr_match<'t, 'a>(node: Option<&'t Node<'a>>) -> Option<&'t ExprMatch<'a>> {
    match node {
        Some(Node::ExprMatch(matched)) => Some(matched),
        _ => None,
    }
}

/// Parses statements taking the replaced statement's place, the first one
/// keeping its leading trivia.
fn parse_replacing<'a>(arena: &'a Arena, replaced: &Node<'a>, source: &str) -> Option<std::vec::Vec<Node<'a>>> {
    let statements = parse_statements(arena, source)?;
    let mut statements: std::vec::Vec<Node<'a>> = statements.into_iter().collect();
    let first = statements.first_mut()?;
    if let Some(from) = leading_token(replaced)
        && leading_token(first).is_some()
    {
        set_leading_trivia(arena, first, from.free_floating);
    }
    Some(statements)
}

/// Handles `$items[match (...) {...}][$key] = $value;`: the match value lands
/// in `$match` first, as Rector does. Returns the statements to put before the
/// changed statement.
fn dim_fetch_match<'a>(
    arena: &'a Arena,
    statement: &mut Node<'a>,
    indent: &str,
    match_name_taken: bool,
) -> Option<std::vec::Vec<Node<'a>>> {
    let source = {
        let Node::StmtExpression(typed) = &*statement else {
            return None;
        };
        let Some(Node::ExprAssign(assign)) = typed.expr.as_ref() else {
            return None;
        };
        let Some(Node::ExprArrayDimFetch(outer)) = assign.var.as_ref() else {
            return None;
        };
        let Some(Node::ExprArrayDimFetch(inner)) = outer.var.as_ref() else {
            return None;
        };
        let Some(match_node @ Node::ExprMatch(matched)) = inner.dim.as_ref() else {
            return None;
        };
        if match_name_taken || loses_comment(match_node) {
            return None;
        }
        switch_source(matched, indent, ArmMode::Assign, "$match")?
    };
    let statements = parse_replacing(arena, statement, &source)?;
    if let Node::StmtExpression(typed) = statement
        && let Some(Node::ExprAssign(assign)) = typed.expr.as_mut()
        && let Some(Node::ExprArrayDimFetch(outer)) = assign.var.as_mut()
        && let Some(Node::ExprArrayDimFetch(inner)) = outer.var.as_mut()
    {
        inner.dim = Some(variable(arena, "$match"));
    }
    if leading_token(statement).is_some() {
        set_leading_trivia(arena, statement, tokens::whitespace(arena, &format!("\n{indent}")));
    }
    Some(statements)
}

/// Writes the switch for a match, each case acting on the arm's value by mode;
/// target is the assigned variable.
fn switch_source(matched: &ExprMatch<'_>, indent: &str, mode: ArmMode, target: &str) -> Option<String> {
    switch_source_with(matched, indent, &|body| match mode {
        ArmMode::Return => format!("return {body};"),
        ArmMode::Assign => format!("{target} = {body};\nbreak;"),
        ArmMode::Echo => format!("echo {body};\nbreak;"),
        ArmMode::Discard => format!("{body};\nbreak;"),
    })
}

fn switch_source_with(
    matched: &ExprMatch<'_>,
    indent: &str,
    arm_statements: &dyn Fn(&str) -> String,
) -> Option<String> {
    let unit = indent_unit(indent);
    let subject = matched.expr.as_ref().map(print).unwrap_or_default();
    let comments = arm_comments(matched)?;
    let mut source = format!("\n{indent}switch ({subject}) {{");
    for (arm, comments) in matched.arms.iter().flatten().zip(&comments) {
        let Node::MatchArm(arm) = arm else {
            return None;
        };
        for comment in comments {
            source.push_str(&format!("\n{indent}{unit}{comment}"));
        }
        if arm.default_tkn.is_some() {
            source.push_str(&format!("\n{indent}{unit}default:"));
        }
        for condition in arm.exprs.iter().flatten() {
            let printed = print(unwrap_brackets(condition));
            // the comments in front of the arm are already above the case
            let printed = match comments.is_empty() {
                true => printed.as_str(),
                false => printed
                    .strip_prefix(leading_trivia(arm).trim_start())
                    .unwrap_or(&printed),
            };
            source.push_str(&format!("\n{indent}{unit}case {printed}:"));
        }
        let statements = match arm.return_expr.as_ref() {
            Some(throw @ Node::ExprThrow(_)) => format!("{};", print(throw)),
            other => arm_statements(&other.map(print).unwrap_or_default()),
        };
        for line in statements.split('\n') {
            source.push_str(&format!("\n{indent}{unit}{unit}{line}"));
        }
    }
    source.push_str(&format!("\n{indent}}}"));
    Some(source)
}

/// Whether the match carries a comment the switch has no place for: one
/// that is not in front of an arm, or one of several lines.
fn loses_comment(node: &Node<'_>) -> bool {
    let Node::ExprMatch(matched) = node else {
        return !comment_text(node).is_empty();
    };
    let mut in_front_of_arms = String::new();
    for arm in matched.arms.iter().flatten() {
        if let Node::MatchArm(arm) = arm {
            in_front_of_arms.push_str(&token_comments(arm_leading_token(arm)));
        }
    }
    arm_comments(matched).is_none() || comment_text(node) != in_front_of_arms
}

/// The comments in front of each arm, which go above the arm's first case as
/// in Rector. None when one of them takes several lines.
fn arm_comments(matched: &ExprMatch<'_>) -> Option<std::vec::Vec<std::vec::Vec<String>>> {
    let mut comments = std::vec::Vec::new();
    for arm in matched.arms.iter().flatten() {
        let Node::MatchArm(arm) = arm else {
            return None;
        };
        let mut lines = std::vec::Vec::new();
        for trivia in arm_leading_token(arm)
            .and_then(|token| token.free_floating)
            .unwrap_or_default()
        {
            if trivia.id != TokenId::T_COMMENT && trivia.id != TokenId::T_DOC_COMMENT {
                continue;
            }
            // a line comment may hold its line break
            let comment = String::from_utf8_lossy(trivia.bytes()).trim_end().to_string();
            if comment.contains('\n') {
                return None;
            }
            lines.push(comment);
        }
        comments.push(lines);
    }
    Some(comments)
}

fn arm_leading_token<'t, 'a>(arm: &'t MatchArm<'a>) -> Option<&'t Token<'a>> {
    match arm.default_tkn {
        Some(token) => Some(token),
        None => arm.exprs.as_ref()?.first().and_then(leading_token),
    }
}

/// The whitespace and comments in front of an arm, as printed.
fn leading_trivia(arm: &MatchArm<'_>) -> String {
    let mut bytes = std::vec::Vec::new();
    for trivia in arm_leading_token(arm)
        .and_then(|token| token.free_floating)
        .unwrap_or_default()
    {
        bytes.extend_from_slice(trivia.bytes());
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn unwrap_brackets<'t, 'a>(mut node: &'t Node<'a>) -> &'t Node<'a> {
    while let Node::ExprBrackets(brackets) = node {
        let Some(inner) = brackets.expr.as_ref() else {
            return node;
        };
        node = inner;
    }
    node
}

/// The switch whose cases each run the expression around a nested match with their arm's value in its place.
fn nested_switch_source<'a>(
    arena: &'a Arena,
    expression: &mut Node<'a>,
    match_id: usize,
    indent: &str,
    before: &str,
    after: &str,
) -> Option<String> {
    let (template, matched) = nested_template(arena, expression, match_id)?;
    let Node::ExprMatch(matched) = &matched else {
        return None;
    };
    switch_source_with(matched, indent, &|body| {
        format!("{before}{};{after}", template.replace(ARM_MARKER, body))
    })
}

/// Prints an expression with the match somewhere inside, [`ARM_MARKER`] in its place for each arm's value to
/// take. The match is taken out and handed back, as the statement is replaced anyway.
fn nested_template<'a>(arena: &'a Arena, expression: &mut Node<'a>, match_id: usize) -> Option<(String, Node<'a>)> {
    let mut matched = None;
    take_match(arena, expression, match_id, &mut matched);
    let matched = matched?;
    Some((print(expression), matched))
}

fn take_match<'a>(arena: &'a Arena, node: &mut Node<'a>, match_id: usize, matched: &mut Option<Node<'a>>) {
    if matched.is_some() {
        return;
    }
    if node_id(node) == match_id {
        let marker = with_leading_of(arena, variable(arena, ARM_MARKER), node);
        *matched = Some(std::mem::replace(node, marker));
        return;
    }
    for_each_child_mut(node, &mut |child| take_match(arena, child, match_id, matched));
}

fn indent_unit(indent: &str) -> &'static str {
    if indent.starts_with('\t') { "\t" } else { "    " }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeMatchToSwitch;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradeMatchToSwitch, Version::new(8, 0), source, expected);
    }

    #[test]
    fn turns_an_assigned_match_into_a_switch() {
        check(
            "<?php
function run($statusCode)
{
    $message = match ($statusCode) {
        200, 300 => null,
        400 => 'not found',
        default => 'unknown status code',
    };
}",
            "<?php
function run($statusCode)
{
    switch ($statusCode) {
        case 200:
        case 300:
            $message = null;
            break;
        case 400:
            $message = 'not found';
            break;
        default:
            $message = 'unknown status code';
            break;
    }
}",
        );
    }

    #[test]
    fn turns_a_returned_match_into_a_switch_of_returns_and_throws() {
        check(
            "<?php
function run($param)
{
    return match ($param) {
        'a' => 'hi',
        default => throw new Exception('no salutation'),
    };
}",
            "<?php
function run($param)
{
    switch ($param) {
        case 'a':
            return 'hi';
        default:
            throw new Exception('no salutation');
    }
}",
        );
    }

    #[test]
    fn wraps_a_match_argument_in_an_invoked_closure() {
        check(
            "<?php
function run($statusCode)
{
    output(match ($statusCode) {
        200 => null,
        default => 'unknown',
    });
}",
            "<?php
function run($statusCode)
{
    output((function () use ($statusCode) {
        switch ($statusCode) {
            case 200:
                return null;
            default:
                return 'unknown';
        }
    })());
}",
        );
    }

    #[test]
    fn turns_an_arrow_function_returning_a_match_into_a_closure() {
        check(
            "<?php
function run()
{
    $mapped = static fn (mixed $default): mixed => match (true) {
        is_string($default) => sprintf('\"%s\"', $default),
        default => $default,
    };
}",
            "<?php
function run()
{
    $mapped = static function (mixed $default): mixed {
        switch (true) {
            case is_string($default):
                return sprintf('\"%s\"', $default);
            default:
                return $default;
        }
    };
}",
        );
    }

    #[test]
    fn assigns_a_match_in_a_dim_fetch_to_a_variable_first() {
        check(
            "<?php
function run($c, $n, $v)
{
    $properties[match ($c) {
        'Error' => 'TypeError',
        default => $c,
    }][$n] = $v;
}",
            "<?php
function run($c, $n, $v)
{
    switch ($c) {
        case 'Error':
            $match = 'TypeError';
            break;
        default:
            $match = $c;
            break;
    }
    $properties[$match][$n] = $v;
}",
        );
    }

    #[test]
    fn puts_each_arm_into_the_expression_around_a_nested_match() {
        check(
            "<?php
function run($value, $first, $second)
{
    return (string) match ($value) {
        1 => 'one',
        default => 'other',
    };
}
function call($value, $first, $second)
{
    $result = (match ($value) {
        1 => $first,
        default => $second,
    })->run();
    (match ($value) {
        1 => $first,
        default => $second,
    })->run(...);
}",
            "<?php
function run($value, $first, $second)
{
    switch ($value) {
        case 1:
            return (string) 'one';
        default:
            return (string) 'other';
    }
}
function call($value, $first, $second)
{
    switch ($value) {
        case 1:
            $result = ($first)->run();
            break;
        default:
            $result = ($second)->run();
            break;
    }
    (match ($value) {
        1 => $first,
        default => $second,
    })->run(...);
}",
        );
    }

    #[test]
    fn puts_the_comments_in_front_of_an_arm_above_its_first_case() {
        check(
            "<?php
function run($statusCode)
{
    $message = match ($statusCode) {
        // success
        200, 300 => null, // closes the line
        /* client error */
        400 => 'not found',
        // fallback
        default => 'unknown status code',
    };
    output(match ($statusCode) {
        // success
        200 => null,
        default => 'unknown',
    });
    $mapped = fn ($default) => match (true) {
        // text
        is_string($default) => 'text',
        default => $default,
    };
}",
            "<?php
function run($statusCode)
{
    switch ($statusCode) {
        // success
        case 200:
        case 300:
            $message = null;
            break;
        // closes the line
        /* client error */
        case 400:
            $message = 'not found';
            break;
        // fallback
        default:
            $message = 'unknown status code';
            break;
    }
    output((function () use ($statusCode) {
        switch ($statusCode) {
            // success
            case 200:
                return null;
            default:
                return 'unknown';
        }
    })());
    $mapped = function ($default) {
        switch (true) {
            // text
            case is_string($default):
                return 'text';
            default:
                return $default;
        }
    };
}",
        );
    }

    #[test]
    fn leaves_a_match_with_a_comment_the_switch_has_no_place_for() {
        let source = "<?php
function run($statusCode)
{
    $onMatch = /* status */ match ($statusCode) {
        200 => null,
        default => 'unknown',
    };
    $inArm = match ($statusCode) {
        200 => // success
            null,
        default => 'unknown',
    };
    $betweenConditions = match ($statusCode) {
        200, /* redirect */ 300 => null,
        default => 'unknown',
    };
    $afterLastArm = match ($statusCode) {
        200 => null,
        default => 'unknown', // fallback
    };
    $severalLines = match ($statusCode) {
        /*
         * success
         */
        200 => null,
        default => 'unknown',
    };
    return (string) match ($statusCode) {
        200 => 'ok',
        default => 'unknown',
        // nothing else
    };
}";
        check(source, source);
    }
}
