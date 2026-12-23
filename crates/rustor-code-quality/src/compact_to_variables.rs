//! Replaces `compact()` with the array it builds: `compact('one', 'two')`
//! becomes `['one' => $one, 'two' => $two]`. The names are read from string
//! literals, or from a variable assigned a list of them once before the call
//! and used for nothing else. Every named variable must be certainly defined
//! at the call: a parameter of the function, or assigned before the call by a
//! statement of its body or of an enclosing `if` branch, or in every branch
//! of an earlier `if` with `else`, and never unset.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{
    Arena, ExprArray, ExprArrayItem, ExprFunctionCall, ExprVariable, IntoNode, Node, ScalarString, StmtIf, Vec,
};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{
    comment_text, inspect, leading_token, replace, set_leading_trivia, token_comments,
};
use rustor_base::rule::internal::tokens;
use rustor_base::rule::internal::variablescope;

/// Replaces `compact('one')` with `['one' => $one]`.
#[derive(Default)]
pub struct CompactToVariables {
    pub php_version: Option<Version>,
}

impl CompactToVariables {
    pub fn new(php_version: Option<Version>) -> Self {
        CompactToVariables { php_version }
    }
}

impl Rule for CompactToVariables {
    fn name(&self) -> &'static str {
        "compact-to-variables"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        // PHP 5.4 introduced the short `[]` array the call is replaced with
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(5, 4)))
        {
            return false;
        }
        let mut replacements = HashMap::new();
        inspect(root, &mut |node| {
            match node {
                Node::StmtFunction(function) => {
                    collect_function(slice(&function.params), slice(&function.stmts), &mut replacements)
                }
                Node::StmtClassMethod(method) => {
                    if let Some(Node::StmtStmtList(list)) = &method.stmt {
                        collect_function(slice(&method.params), slice(&list.stmts), &mut replacements);
                    }
                }
                Node::ExprClosure(closure) => {
                    collect_function(slice(&closure.params), slice(&closure.stmts), &mut replacements)
                }
                _ => {}
            }
            true
        });
        if replacements.is_empty() {
            return false;
        }
        let mut changed = false;
        replace(root, &mut |node| {
            let names = replacements.get(&node_id(node))?;
            let leading = leading_token(node).and_then(|token| token.free_floating);
            changed = true;
            Some(build_array(context.arena, names, leading))
        });
        changed
    }
}

fn slice<'t, 'a>(nodes: &'t Option<Vec<'a, Node<'a>>>) -> &'t [Node<'a>] {
    nodes.as_deref().unwrap_or_default()
}

/// Finds the compact() calls of one function body whose names are all
/// certainly defined at the call.
fn collect_function(
    params: &[Node<'_>],
    statements: &[Node<'_>],
    replacements: &mut HashMap<usize, std::vec::Vec<String>>,
) {
    if statements.iter().any(has_unsafe_unset) {
        return;
    }
    let mut defined = HashSet::new();
    for param in params {
        if let Node::Parameter(param) = param
            && let Some(name) = plain_variable_name(param.var.as_ref())
        {
            defined.insert(name.to_string());
        }
    }

    let mut name_lists: HashMap<String, std::vec::Vec<String>> = HashMap::new();
    walk_block(statements, &mut defined, &mut name_lists, statements, replacements);
}

/// Walks the statements of one block in order, collecting the compact()
/// calls whose names are certainly defined at the call. Nested `if` and `{}`
/// blocks are walked too, other statements stay opaque.
fn walk_block(
    statements: &[Node<'_>],
    defined: &mut HashSet<String>,
    name_lists: &mut HashMap<String, std::vec::Vec<String>>,
    body: &[Node<'_>],
    replacements: &mut HashMap<usize, std::vec::Vec<String>>,
) {
    for statement in statements {
        match statement {
            Node::StmtIf(if_statement) => {
                walk_if(if_statement, defined, name_lists, body, replacements);
                continue;
            }
            Node::StmtStmtList(list) => {
                walk_block(slice(&list.stmts), defined, name_lists, body, replacements);
                continue;
            }
            _ => {}
        }
        collect_calls(statement, defined, name_lists, body, replacements);

        let mut assigned = std::vec::Vec::new();
        if let Node::StmtExpression(expression) = statement
            && let Some(expr) = expression.expr.as_ref()
        {
            assignment_targets(expr, &mut assigned);
        }
        for name in assigned {
            defined.insert(name.to_string());
            name_lists.remove(name);
        }
        if let Some((assigned_name, Some(value))) = top_level_assignment(statement)
            && let Some(names) = literal_names(value)
        {
            name_lists.insert(assigned_name.to_string(), names);
        }
    }
}

/// Walks every branch of an `if` on its own. A variable is defined after the
/// `if` when each branch that does not return or throw defines it, and there
/// is an `else`.
fn walk_if(
    if_statement: &StmtIf<'_>,
    defined: &mut HashSet<String>,
    name_lists: &mut HashMap<String, std::vec::Vec<String>>,
    body: &[Node<'_>],
    replacements: &mut HashMap<usize, std::vec::Vec<String>>,
) {
    let mut branches = std::vec::Vec::new();
    if let Some(condition) = if_statement.cond.as_ref() {
        collect_calls(condition, defined, name_lists, body, replacements);
    }
    branches.extend(if_statement.stmt.as_ref());
    for else_if in slice(&if_statement.else_if) {
        if let Node::StmtElseIf(else_if) = else_if {
            if let Some(condition) = else_if.cond.as_ref() {
                collect_calls(condition, defined, name_lists, body, replacements);
            }
            branches.extend(else_if.stmt.as_ref());
        }
    }
    let else_branch = match &if_statement.r#else {
        Some(Node::StmtElse(else_statement)) => else_statement.stmt.as_ref(),
        _ => None,
    };
    branches.extend(else_branch);

    let mut ends = std::vec::Vec::new();
    for branch in branches {
        let statements = branch_statements(branch);
        let mut branch_defined = defined.clone();
        let mut branch_name_lists = name_lists.clone();
        walk_block(
            statements,
            &mut branch_defined,
            &mut branch_name_lists,
            body,
            replacements,
        );
        if !statements.last().is_some_and(terminates) {
            ends.push(branch_defined);
        }
    }
    if else_branch.is_none() {
        return;
    }
    if let Some((first, rest)) = ends.split_first() {
        *defined = first
            .iter()
            .filter(|name| rest.iter().all(|end| end.contains(*name)))
            .cloned()
            .collect();
    }
}

/// The statements of an `if` branch, with or without braces.
fn branch_statements<'t, 'a>(branch: &'t Node<'a>) -> &'t [Node<'a>] {
    match branch {
        Node::StmtStmtList(list) => slice(&list.stmts),
        other => std::slice::from_ref(other),
    }
}

/// Whether a statement leaves the function, so the code after it never runs.
fn terminates(statement: &Node<'_>) -> bool {
    match statement {
        Node::StmtReturn(_) | Node::StmtThrow(_) => true,
        Node::StmtExpression(expression) => matches!(expression.expr, Some(Node::ExprThrow(_))),
        _ => false,
    }
}

/// Records the compact() calls of a statement whose names are all defined.
fn collect_calls(
    statement: &Node<'_>,
    defined: &HashSet<String>,
    name_lists: &HashMap<String, std::vec::Vec<String>>,
    body: &[Node<'_>],
    replacements: &mut HashMap<usize, std::vec::Vec<String>>,
) {
    for call in compact_calls(statement) {
        let Some(names) = compact_names(call, name_lists, body) else {
            continue;
        };
        if names.iter().all(|name| defined.contains(&format!("${name}"))) {
            replacements.insert(node_id(call), names);
        }
    }
}

/// The plain variables an assignment expression defines: `$one = ...`,
/// `[$one, $two] = ...`, `list($one) = ...` and each `$one = $two = ...`.
fn assignment_targets<'a>(expr: &Node<'a>, names: &mut std::vec::Vec<&'a str>) {
    let (var, value) = match expr {
        Node::ExprAssign(assign) => (assign.var.as_ref(), assign.expr.as_ref()),
        Node::ExprAssignReference(assign) => (assign.var.as_ref(), assign.expr.as_ref()),
        _ => return,
    };
    if let Some(var) = var {
        destructured_variables(var, names);
    }
    if let Some(value) = value {
        assignment_targets(value, names);
    }
}

fn destructured_variables<'a>(target: &Node<'a>, names: &mut std::vec::Vec<&'a str>) {
    let items = match target {
        Node::ExprVariable(_) => {
            names.extend(plain_variable_name(Some(target)));
            return;
        }
        Node::ExprArray(array) => slice(&array.items),
        Node::ExprList(list) => slice(&list.items),
        _ => return,
    };
    for item in items {
        if let Node::ExprArrayItem(item) = item
            && let Some(value) = item.val.as_ref()
        {
            destructured_variables(value, names);
        }
    }
}

/// The compact() calls of a statement that run in its own function, not in a
/// nested closure, arrow function or class.
fn compact_calls<'t, 'a>(statement: &'t Node<'a>) -> std::vec::Vec<&'t Node<'a>> {
    let mut calls = std::vec::Vec::new();
    inspect(statement, &mut |node| match node {
        Node::ExprClosure(_)
        | Node::ExprArrowFunction(_)
        | Node::StmtFunction(_)
        | Node::StmtClass(_)
        | Node::StmtTrait(_)
        | Node::StmtInterface(_)
        | Node::StmtEnum(_) => false,
        Node::ExprFunctionCall(call) => {
            if funccall::single_name_part(call.function.as_ref())
                .is_some_and(|part| text(part.value).eq_ignore_ascii_case("compact"))
            {
                calls.push(node);
            }
            true
        }
        _ => true,
    });
    calls
}

/// The variable names a compact() call collects: string literal arguments, or
/// one variable holding a literal list that is used only as the argument of
/// compact() calls.
fn compact_names(
    node: &Node<'_>,
    name_lists: &HashMap<String, std::vec::Vec<String>>,
    body: &[Node<'_>],
) -> Option<std::vec::Vec<String>> {
    let Node::ExprFunctionCall(call) = node else {
        return None;
    };
    let count = slice(&call.args).len();
    if count == 0 || comment_text(node) != token_comments(leading_token(node)) {
        return None;
    }

    if let Some(list_call) = funccall::named(node, "compact", 1)
        && let Some(list_name) = argument_exprs(list_call)
            .first()
            .and_then(|expr| plain_variable_name(Some(expr)))
    {
        let names = name_lists.get(list_name)?;
        let mentions: usize = body
            .iter()
            .map(|statement| variablescope::count_variable(statement, list_name))
            .sum();
        let arguments: usize = body
            .iter()
            .map(|statement| count_compact_argument(statement, list_name))
            .sum();
        return (mentions == 1 + arguments).then(|| names.clone());
    }

    let call = funccall::named(node, "compact", count)?;
    argument_exprs(call).into_iter().map(literal_name).collect()
}

fn argument_exprs<'t, 'a>(call: &'t ExprFunctionCall<'a>) -> std::vec::Vec<&'t Node<'a>> {
    slice(&call.args)
        .iter()
        .filter_map(|argument| match argument {
            Node::Argument(argument) => argument.expr.as_ref(),
            _ => None,
        })
        .collect()
}

/// Counts the compact() calls taking the named variable as their only argument.
fn count_compact_argument(body: &Node<'_>, list_name: &str) -> usize {
    let mut count = 0;
    inspect(body, &mut |node| {
        if let Some(call) = funccall::named(node, "compact", 1)
            && argument_exprs(call)
                .first()
                .and_then(|expr| plain_variable_name(Some(expr)))
                == Some(list_name)
        {
            count += 1;
        }
        true
    });
    count
}

/// A `$name = value;` statement's name and value.
fn top_level_assignment<'t, 'a>(statement: &'t Node<'a>) -> Option<(&'a str, Option<&'t Node<'a>>)> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let Some(Node::ExprAssign(assign)) = &expression.expr else {
        return None;
    };
    let name = plain_variable_name(assign.var.as_ref())?;
    Some((name, assign.expr.as_ref()))
}

/// An array literal of variable-name strings without keys.
fn literal_names(value: &Node<'_>) -> Option<std::vec::Vec<String>> {
    let Node::ExprArray(array) = value else {
        return None;
    };
    let items = slice(&array.items);
    if items.is_empty() {
        return None;
    }
    items
        .iter()
        .map(|item| {
            let Node::ExprArrayItem(item) = item else {
                return None;
            };
            if item.key.is_some() || item.ellipsis_tkn.is_some() || item.ampersand_tkn.is_some() {
                return None;
            }
            literal_name(item.val.as_ref()?)
        })
        .collect()
}

/// A quoted variable name, `'one'` or `"one"`.
fn literal_name(expr: &Node<'_>) -> Option<String> {
    let Node::ScalarString(scalar) = expr else {
        return None;
    };
    if scalar.minus_tkn.is_some() {
        return None;
    }
    let raw = text(scalar.value).as_bytes();
    if raw.len() < 2 || (raw[0] != b'\'' && raw[0] != b'"') || raw[raw.len() - 1] != raw[0] {
        return None;
    }
    let name = &raw[1..raw.len() - 1];
    let valid = name
        .first()
        .is_some_and(|first| first.is_ascii_alphabetic() || *first == b'_')
        && name.iter().all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_');
    if !valid || name == b"this" {
        return None;
    }
    Some(String::from_utf8_lossy(name).into_owned())
}

/// Whether a body unsets a plain local variable, which would leave a name
/// compact() then skips.
fn has_unsafe_unset(body: &Node<'_>) -> bool {
    let mut found = false;
    inspect(body, &mut |node| {
        if let Node::StmtUnset(unset) = node
            && slice(&unset.vars)
                .iter()
                .any(|variable| matches!(variable, Node::ExprVariable(_)))
        {
            found = true;
        }
        !found
    });
    found
}

/// A variable's name as written, `$` included.
fn plain_variable_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::ExprVariable(variable)) = node else {
        return None;
    };
    identifier_name(variable.name.as_ref())
}

fn build_array<'a>(arena: &'a Arena, names: &[String], leading: tokens::Trivia<'a>) -> Node<'a> {
    let mut items = Vec::new_in(arena);
    let mut separators = Vec::new_in(arena);
    for (index, name) in names.iter().enumerate() {
        let key_leading = if index > 0 {
            separators.push(tokens::char_token(arena, b','));
            tokens::whitespace(arena, " ")
        } else {
            None
        };
        let key = tokens::with_trivia(
            arena,
            tokens::token(arena, TokenId::T_CONSTANT_ENCAPSED_STRING, &format!("'{name}'")),
            key_leading,
        );
        let arrow = tokens::with_trivia(
            arena,
            tokens::token(arena, TokenId::T_DOUBLE_ARROW, "=>"),
            tokens::whitespace(arena, " "),
        );
        let mut name_node =
            rustor_base::rule::internal::nodeutil::identifier(arena, TokenId::T_VARIABLE, &format!("${name}"));
        set_leading_trivia(arena, &mut name_node, tokens::whitespace(arena, " "));
        items.push(
            ExprArrayItem {
                key: Some(
                    ScalarString {
                        string_tkn: Some(key),
                        value: key.value,
                        ..Default::default()
                    }
                    .node(arena),
                ),
                double_arrow_tkn: Some(arrow),
                val: Some(
                    ExprVariable {
                        name: Some(name_node),
                        ..Default::default()
                    }
                    .node(arena),
                ),
                ..Default::default()
            }
            .node(arena),
        );
    }
    ExprArray {
        open_bracket_tkn: Some(tokens::with_trivia(arena, tokens::char_token(arena, b'['), leading)),
        items: Some(items),
        separator_tkns: (!separators.is_empty()).then_some(separators),
        close_bracket_tkn: Some(tokens::char_token(arena, b']')),
        ..Default::default()
    }
    .node(arena)
}

fn node_id(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn assert_default(source: &str, expected: &str) {
        assert_rule(&CompactToVariables::default(), source, expected);
    }

    #[test]
    fn builds_the_array_from_assigned_variables() {
        assert_default(
            "<?php\nfunction run() {\n    $checkout = 'one';\n    $form = 'two';\n    return compact('checkout', 'form');\n}",
            "<?php\nfunction run() {\n    $checkout = 'one';\n    $form = 'two';\n    return ['checkout' => $checkout, 'form' => $form];\n}",
        );
    }

    #[test]
    fn builds_the_array_from_parameters() {
        assert_default(
            "<?php\nfunction run($one, $two) {\n    return compact(\"one\", 'two');\n}",
            "<?php\nfunction run($one, $two) {\n    return ['one' => $one, 'two' => $two];\n}",
        );
    }

    #[test]
    fn reads_the_names_from_a_list_variable() {
        assert_default(
            "<?php\nfunction run($one, $two) {\n    $names = ['one', 'two'];\n    $misc = compact($names);\n    return compact($names) + $misc;\n}",
            "<?php\nfunction run($one, $two) {\n    $names = ['one', 'two'];\n    $misc = ['one' => $one, 'two' => $two];\n    return ['one' => $one, 'two' => $two] + $misc;\n}",
        );
    }

    #[test]
    fn builds_the_array_from_destructured_variables() {
        assert_default(
            "<?php\nfunction run($parsed) {\n    [$p, $q] = unpack('ii', $parsed['publicKey']);\n    list($g) = unpack('i', $parsed['g']);\n    $comment = $parsed['comment'];\n    return compact('p', 'q', 'g', 'comment');\n}",
            "<?php\nfunction run($parsed) {\n    [$p, $q] = unpack('ii', $parsed['publicKey']);\n    list($g) = unpack('i', $parsed['g']);\n    $comment = $parsed['comment'];\n    return ['p' => $p, 'q' => $q, 'g' => $g, 'comment' => $comment];\n}",
        );
    }

    #[test]
    fn builds_the_array_from_keyed_destructuring() {
        assert_default(
            "<?php\nfunction run($components) {\n    [\n        'comment' => $comment,\n        'public' => $public,\n    ] = $components;\n    unset($components['public']);\n    [$p, $q] = unpack('ii', $public);\n    return compact('p', 'q', 'comment');\n}",
            "<?php\nfunction run($components) {\n    [\n        'comment' => $comment,\n        'public' => $public,\n    ] = $components;\n    unset($components['public']);\n    [$p, $q] = unpack('ii', $public);\n    return ['p' => $p, 'q' => $q, 'comment' => $comment];\n}",
        );
    }

    #[test]
    fn builds_the_array_inside_an_if_branch() {
        assert_default(
            "<?php\nfunction run($parsed) {\n    if (isset($parsed['paddedKey'])) {\n        [$p, $q, $comment] = unpack('i2s', $parsed['paddedKey']);\n        return compact('p', 'q', 'comment');\n    }\n    return [];\n}",
            "<?php\nfunction run($parsed) {\n    if (isset($parsed['paddedKey'])) {\n        [$p, $q, $comment] = unpack('i2s', $parsed['paddedKey']);\n        return ['p' => $p, 'q' => $q, 'comment' => $comment];\n    }\n    return [];\n}",
        );
    }

    #[test]
    fn builds_the_array_in_a_nested_if() {
        assert_default(
            "<?php\nfunction run($key) {\n    $curve = new Curve();\n    if ($curve instanceof EdwardsCurve) {\n        $QA = extract_point($key->x);\n        if (!isset($key->d)) {\n            return compact('curve', 'QA');\n        }\n        return compact('curve', 'QA') + secret($key->d);\n    }\n    return [];\n}",
            "<?php\nfunction run($key) {\n    $curve = new Curve();\n    if ($curve instanceof EdwardsCurve) {\n        $QA = extract_point($key->x);\n        if (!isset($key->d)) {\n            return ['curve' => $curve, 'QA' => $QA];\n        }\n        return ['curve' => $curve, 'QA' => $QA] + secret($key->d);\n    }\n    return [];\n}",
        );
    }

    #[test]
    fn builds_the_array_from_chained_and_destructured_assignments() {
        assert_default(
            "<?php\nfunction run($private) {\n    $primes = $coefficients = [];\n    [$exponent, $primes[1], $coefficients[2]] = unpack('iii', $private);\n    return compact('exponent', 'primes', 'coefficients');\n}",
            "<?php\nfunction run($private) {\n    $primes = $coefficients = [];\n    [$exponent, $primes[1], $coefficients[2]] = unpack('iii', $private);\n    return ['exponent' => $exponent, 'primes' => $primes, 'coefficients' => $coefficients];\n}",
        );
    }

    #[test]
    fn builds_the_array_from_a_variable_assigned_in_every_branch() {
        assert_default(
            "<?php\nfunction run($parts) {\n    if (!isset($parts[1])) {\n        $key = decode($parts[0]);\n        $comment = null;\n    } elseif ($parts[0] === '') {\n        throw new Exception('Empty type');\n    } else {\n        $asciiType = $parts[0];\n        $key = decode($parts[1]);\n        $comment = $parts[2] ?? null;\n    }\n    [$type] = unpack('s', $key);\n    $publicKey = $key;\n    return compact('type', 'publicKey', 'comment');\n}",
            "<?php\nfunction run($parts) {\n    if (!isset($parts[1])) {\n        $key = decode($parts[0]);\n        $comment = null;\n    } elseif ($parts[0] === '') {\n        throw new Exception('Empty type');\n    } else {\n        $asciiType = $parts[0];\n        $key = decode($parts[1]);\n        $comment = $parts[2] ?? null;\n    }\n    [$type] = unpack('s', $key);\n    $publicKey = $key;\n    return ['type' => $type, 'publicKey' => $publicKey, 'comment' => $comment];\n}",
        );
    }

    #[test]
    fn keeps_a_variable_assigned_in_only_some_branches() {
        let source = "<?php\nfunction run($parts) {\n    if (!isset($parts[1])) {\n        $key = $parts[0];\n    } else {\n        $asciiType = $parts[0];\n        $key = $parts[1];\n    }\n    return compact('key', 'asciiType');\n}";
        assert_default(source, source);
    }

    #[test]
    fn keeps_a_variable_assigned_in_branches_without_else() {
        let source = "<?php\nfunction run($flag) {\n    if ($flag) {\n        $one = 1;\n    } elseif (!$flag) {\n        $one = 2;\n    }\n    return compact('one');\n}";
        assert_default(source, source);
    }

    #[test]
    fn keeps_a_variable_assigned_in_a_sibling_branch() {
        let source = "<?php\nfunction run($flag) {\n    if ($flag) {\n        $one = 1;\n    } else {\n        return compact('one');\n    }\n    return [];\n}";
        assert_default(source, source);
    }

    #[test]
    fn keeps_a_variable_from_extract() {
        let source = "<?php\nfunction run($components) {\n    extract($components);\n    [$p, $q] = unpack('ii', $public);\n    return compact('p', 'q', 'comment');\n}";
        assert_default(source, source);
    }

    #[test]
    fn keeps_a_list_variable_used_elsewhere() {
        let source =
            "<?php\nfunction run($one) {\n    $names = ['one'];\n    $names[] = 'two';\n    return compact($names);\n}";
        assert_default(source, source);
    }

    #[test]
    fn keeps_a_non_literal_list() {
        let source = "<?php\nfunction run($magicNames) {\n    $names = [$magicNames];\n    return compact($names);\n}";
        assert_default(source, source);
    }

    #[test]
    fn keeps_a_variable_assigned_only_conditionally() {
        let source =
            "<?php\nfunction run($flag) {\n    if ($flag) {\n        $one = 1;\n    }\n    return compact('one');\n}";
        assert_default(source, source);
    }

    #[test]
    fn keeps_a_variable_assigned_after_the_call() {
        let source = "<?php\nfunction run() {\n    $result = compact('one');\n    $one = 1;\n    return $result;\n}";
        assert_default(source, source);
    }

    #[test]
    fn keeps_an_unset_variable() {
        let source = "<?php\nfunction run($one) {\n    unset($one);\n    return compact('one');\n}";
        assert_default(source, source);
    }

    #[test]
    fn keeps_a_call_outside_a_function() {
        let source = "<?php\n$one = 1;\nreturn compact('one');";
        assert_default(source, source);
    }

    #[test]
    fn keeps_a_call_in_an_arrow_function() {
        let source = "<?php\nfunction run($one) {\n    return fn() => compact('one');\n}";
        assert_default(source, source);
    }
}
