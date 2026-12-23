//! Removes the `PREG_UNMATCHED_AS_NULL` flag, which PHP 7.2 added, from `preg_match()` and `preg_match_all()`,
//! turning the empty strings of unmatched groups into null afterwards.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Arena, ExprFunctionCall, Node, Vec};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::positional_arguments;
use rustor_base::rule::internal::downgrade::{
    Parent, clean_flags, is_constant, is_function_like, node_id, replace_expression, statements_after, take_close_tag,
};
use rustor_base::rule::internal::funccall::{plain_string, single_name_part};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{indentation, inspect, inspect_mut, rewrite_statements};
use rustor_base::rule::internal::snippet::print;
use rustor_base::rule::internal::tokens;

const FLAG: &[&str] = &["PREG_UNMATCHED_AS_NULL"];

const REGEX_FUNCTIONS: &[&str] = &["preg_match", "preg_match_all"];

/// Downgrades the `PREG_UNMATCHED_AS_NULL` flag.
#[derive(Default)]
pub struct DowngradePregUnmatchedAsNullConstant;

impl Rule for DowngradePregUnmatchedAsNullConstant {
    fn name(&self) -> &'static str {
        "downgrade-preg-unmatched-as-null-constant"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["preg_unmatched_as_null"]
    }

    /// Rewrites a call in an expression statement or an if condition, its matches written to a plain variable.
    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClassConstList(constants) = node else {
                return true;
            };
            for constant_node in constants.consts.iter_mut().flatten() {
                let parent = match &*constant_node {
                    Node::StmtConstant(constant) => match &constant.expr {
                        Some(expr) if is_constant(expr, FLAG) => Parent::of(constant_node, expr),
                        _ => continue,
                    },
                    _ => continue,
                };
                if let Node::StmtConstant(constant) = constant_node
                    && let Some(expr) = constant.expr.as_mut()
                    && let Some(replacement) = replace_expression(arena, "512", expr, parent)
                {
                    constant.expr = Some(replacement);
                    changed = true;
                }
                break;
            }
            false
        });

        let dynamic_names = regex_function_variables(root);
        rewrite_statements(root, &mut |statements| {
            let original = std::mem::replace(statements, Vec::new_in(arena));
            for mut statement in original {
                let walk = rewrite(arena, &mut statement, &dynamic_names, &mut changed);
                statements.push(statement);
                if let Some(walk) = walk {
                    statements.extend(walk);
                }
            }
        });
        changed
    }
}

/// Removes the flag from the first regex call of the statement, returning the walk to put after it; the walk
/// goes into the body instead, and none is returned, for an if on the call. Sets changed when it removed the flag.
fn rewrite<'a>(
    arena: &'a Arena,
    statement: &mut Node<'a>,
    dynamic_names: &HashSet<usize>,
    changed: &mut bool,
) -> Option<Vec<'a, Node<'a>>> {
    let searched = match &*statement {
        Node::StmtExpression(typed) => typed.expr.as_ref()?,
        Node::StmtIf(typed) => typed.cond.as_ref()?,
        _ => return None,
    };
    let call_node = first_regex_call(searched, dynamic_names)?;
    let call_id = node_id(call_node);
    let Node::ExprFunctionCall(call) = call_node else {
        return None;
    };
    let arguments = positional_arguments(call.args.as_deref().unwrap_or_default())?;
    if arguments.len() < 4 {
        return None;
    }
    let matches = arguments[2].expr.as_ref()?;
    let Node::ExprVariable(variable) = matches else {
        return None;
    };
    if !matches!(variable.name, Some(Node::Identifier(_))) {
        return None;
    }
    let matches_source = print(matches);

    let indent = indentation(statement);
    let in_body =
        matches!(&*statement, Node::StmtIf(typed) if typed.cond.as_ref().is_some_and(|cond| node_id(cond) == call_id));
    let mut walk_indent = indent.clone();
    if in_body {
        let Node::StmtIf(typed) = &*statement else {
            return None;
        };
        let Some(Node::StmtStmtList(body)) = &typed.stmt else {
            return None;
        };
        walk_indent = format!("{indent}    ");
        if let Some(first) = body.stmts.as_deref().and_then(<[Node<'_>]>::first) {
            walk_indent = indentation(first);
        }
    }
    let mut walk = statements_after(arena, &walk_code(&matches_source, &walk_indent), &walk_indent)?;

    let mut removed = false;
    let searched = match statement {
        Node::StmtExpression(typed) => typed.expr.as_mut()?,
        Node::StmtIf(typed) => typed.cond.as_mut()?,
        _ => return None,
    };
    inspect_mut(searched, &mut |node| {
        if removed || node_id(node) != call_id {
            return !removed;
        }
        if let Node::ExprFunctionCall(call) = node {
            removed = remove_flag(arena, call);
        }
        false
    });
    if !removed {
        return None;
    }
    *changed = true;

    if in_body {
        if let Node::StmtIf(typed) = statement
            && let Some(Node::StmtStmtList(body)) = typed.stmt.as_mut()
        {
            let existing = body.stmts.take();
            walk.extend(existing.into_iter().flatten());
            body.stmts = Some(walk);
        }
        return None;
    }
    if let Node::StmtExpression(expression) = statement {
        let tail = take_close_tag(arena, expression);
        if !tail.is_empty()
            && let Some(Node::StmtExpression(first)) = walk.first_mut()
            && let Some(semicolon) = first.semi_colon_tkn
        {
            let value = format!("{}{tail}", text(semicolon.value));
            first.semi_colon_tkn = Some(tokens::with_value(arena, semicolon, &value));
        }
    }
    Some(walk)
}

/// Drops the flag from the flags argument: from a `|` chain, or the argument itself when nothing follows it, else
/// 0 takes its place.
fn remove_flag<'a>(arena: &'a Arena, call: &mut ExprFunctionCall<'a>) -> bool {
    let Some(arguments) = call.args.as_mut() else {
        return false;
    };
    let count = arguments.len();
    let Some(flags_node) = arguments.get_mut(3) else {
        return false;
    };
    let parent = match &*flags_node {
        Node::Argument(flags) => match &flags.expr {
            Some(expr) => {
                if is_constant(expr, FLAG) && count == 4 {
                    arguments.truncate(3);
                    if let Some(separators) = call.separator_tkns.as_mut()
                        && separators.len() > 2
                    {
                        separators.truncate(2);
                    }
                    return true;
                }
                Parent::of(flags_node, expr)
            }
            None => return false,
        },
        _ => return false,
    };
    let Node::Argument(flags) = flags_node else {
        return false;
    };
    let Some(expr) = flags.expr.as_mut() else {
        return false;
    };
    match clean_flags(arena, expr, parent, FLAG) {
        Some(cleaned) => {
            flags.expr = Some(cleaned);
            true
        }
        None => false,
    }
}

fn walk_code(matches: &str, indent: &str) -> String {
    format!(
        "array_walk_recursive({matches}, function (&$value) {{\n{indent}    if ($value === '') {{\n{indent}        $value = null;\n{indent}    }}\n{indent}}});"
    )
}

/// The first `preg_match()` or `preg_match_all()` call the expression evaluates itself, outside a nested function.
fn first_regex_call<'t, 'a>(expression: &'t Node<'a>, dynamic_names: &HashSet<usize>) -> Option<&'t Node<'a>> {
    let mut found = None;
    inspect(expression, &mut |node| {
        if found.is_some() || is_function_like(node) {
            return false;
        }
        let Node::ExprFunctionCall(call) = node else {
            return true;
        };
        let by_name = single_name_part(call.function.as_ref())
            .is_some_and(|part| REGEX_FUNCTIONS.contains(&text(part.value).to_lowercase().as_str()));
        if by_name
            || call
                .function
                .as_ref()
                .is_some_and(|function| dynamic_names.contains(&node_id(function)))
        {
            found = Some(node);
        }
        found.is_none()
    });
    found
}

/// What one scope does with its variables.
#[derive(Default)]
struct ScopeUses {
    calls: HashMap<String, std::vec::Vec<usize>>,
    assigned: HashMap<String, usize>,
    other: HashSet<String>,
}

/// Marks, by node id, the `$name` of each `$name(...)` call whose variable every write in its function sets to
/// 'preg_match' or 'preg_match_all', directly or through a ternary, and nothing else touches.
fn regex_function_variables(root: &Node<'_>) -> HashSet<usize> {
    let mut scopes = vec![root];
    inspect(root, &mut |node| {
        if is_function_like(node) {
            scopes.push(node);
        }
        true
    });
    let mut marked = HashSet::new();
    for scope in scopes {
        let mut uses = ScopeUses::default();
        inspect(scope, &mut |node| visit(node, scope, &mut uses));
        for (name, functions) in uses.calls {
            if uses.assigned.get(&name).is_some_and(|count| *count > 0) && !uses.other.contains(&name) {
                marked.extend(functions);
            }
        }
    }
    marked
}

fn visit(node: &Node<'_>, scope: &Node<'_>, uses: &mut ScopeUses) -> bool {
    if node_id(node) != node_id(scope) && is_function_like(node) {
        return false;
    }
    match node {
        Node::ExprAssign(assign) => {
            if let Some(name) = variable_name(assign.var.as_ref()) {
                if assign.expr.as_ref().is_some_and(is_regex_name) {
                    *uses.assigned.entry(name).or_default() += 1;
                } else {
                    uses.other.insert(name);
                }
                if let Some(expr) = &assign.expr {
                    inspect(expr, &mut |child| visit(child, scope, uses));
                }
                return false;
            }
        }
        Node::ExprFunctionCall(call) => {
            if let Some(name) = variable_name(call.function.as_ref()) {
                if let Some(function) = &call.function {
                    uses.calls.entry(name).or_default().push(node_id(function));
                }
                for argument in call.args.iter().flatten() {
                    inspect(argument, &mut |child| visit(child, scope, uses));
                }
                return false;
            }
        }
        Node::ExprVariable(_) => {
            if let Some(name) = variable_name(Some(node)) {
                uses.other.insert(name);
            }
        }
        _ => {}
    }
    true
}

fn is_regex_name(expr: &Node<'_>) -> bool {
    if let Node::ExprTernary(ternary) = expr
        && let Some(if_true) = &ternary.if_true
    {
        return is_regex_name(if_true) && ternary.if_false.as_ref().is_some_and(is_regex_name);
    }
    if let Node::ExprBrackets(brackets) = expr {
        return brackets.expr.as_ref().is_some_and(is_regex_name);
    }
    plain_string(expr).is_some_and(|name| REGEX_FUNCTIONS.contains(&name))
}

fn variable_name(node: Option<&Node<'_>>) -> Option<String> {
    let Some(Node::ExprVariable(variable)) = node else {
        return None;
    };
    match &variable.name {
        Some(Node::Identifier(identifier)) => Some(text(identifier.value).to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradePregUnmatchedAsNullConstant;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(
            &DowngradePregUnmatchedAsNullConstant,
            Version::new(8, 4),
            source,
            expected,
        );
    }

    #[test]
    fn removes_the_flag_argument() {
        check(
            "<?php
function run()
{
    preg_match('/(a)(b)*(c)/', 'ac', $matches, PREG_UNMATCHED_AS_NULL);
}",
            "<?php
function run()
{
    preg_match('/(a)(b)*(c)/', 'ac', $matches);
    array_walk_recursive($matches, function (&$value) {
        if ($value === '') {
            $value = null;
        }
    });
}",
        );
    }

    #[test]
    fn drops_the_flag_from_a_chain() {
        check(
            r"<?php
function run($flags)
{
    $result = preg_match_all('/a/', 'ac', $matches, $flags | \PREG_OFFSET_CAPTURE | \PREG_UNMATCHED_AS_NULL);
}",
            r"<?php
function run($flags)
{
    $result = preg_match_all('/a/', 'ac', $matches, $flags | \PREG_OFFSET_CAPTURE);
    array_walk_recursive($matches, function (&$value) {
        if ($value === '') {
            $value = null;
        }
    });
}",
        );
    }

    #[test]
    fn replaces_the_flag_with_0_when_an_offset_follows() {
        check(
            "<?php
function run($offset)
{
    preg_match('/a/', 'ac', $matches, PREG_UNMATCHED_AS_NULL, $offset);
}",
            "<?php
function run($offset)
{
    preg_match('/a/', 'ac', $matches, 0, $offset);
    array_walk_recursive($matches, function (&$value) {
        if ($value === '') {
            $value = null;
        }
    });
}",
        );
    }

    #[test]
    fn puts_the_walk_in_the_body_of_an_if_on_the_call() {
        check(
            "<?php
function run($regexp, $flags)
{
    if (preg_match($regexp, 'ac', $matches, $flags | PREG_UNMATCHED_AS_NULL)) {
        return $matches;
    }
}",
            "<?php
function run($regexp, $flags)
{
    if (preg_match($regexp, 'ac', $matches, $flags)) {
        array_walk_recursive($matches, function (&$value) {
            if ($value === '') {
                $value = null;
            }
        });
        return $matches;
    }
}",
        );
    }

    #[test]
    fn gives_a_class_constant_the_flag_value() {
        check(
            r"<?php
class Flags
{
    public const UNMATCHED = \PREG_UNMATCHED_AS_NULL;
}",
            "<?php
class Flags
{
    public const UNMATCHED = 512;
}",
        );
    }

    #[test]
    fn leaves_other_flags_alone() {
        let source = "<?php
preg_match('/a/', 'ac', $matches, PREG_OFFSET_CAPTURE | PREG_SET_ORDER);";
        check(source, source);
    }

    #[test]
    fn leaves_a_call_through_an_unknown_variable_alone() {
        let source = "<?php
function run($match)
{
    $match('/a/', 'ac', $matches, PREG_UNMATCHED_AS_NULL);
}";
        check(source, source);
    }
}
