//! Drops the key variable of a `foreach ($x as $key => $value)` when, as Rector reads it, neither the body nor
//! anything after the loop mentions it, along with a `@var` line for it in the docblock above. A scope that reaches
//! variables by a runtime name - compact(), $$name, eval, include - keeps every key, as does one binding the key
//! by reference.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Arena, Node, StmtForeach};
use php_parser::token::{Token, TokenId};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::methodnever::body_statements;
use rustor_base::rule::internal::nodeutil::node_id;
use rustor_base::rule::internal::{docblock, funccall, nativeclass, nativefunction, nodeutil, nodewalk, tokens};

/// Functions that reach the variables of the calling scope by name.
const DYNAMIC_ACCESS_FUNCTIONS: &[&str] = &["compact", "extract", "get_defined_vars", "parse_str"];

/// Removes the unread key variable of a keyed foreach.
pub struct RemoveUnusedForeachKey;

impl Rule for RemoveUnusedForeachKey {
    fn name(&self) -> &'static str {
        "remove-unused-foreach-key"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["foreach"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            if matches!(
                node,
                Node::Root(_)
                    | Node::StmtFunction(_)
                    | Node::StmtClassMethod(_)
                    | Node::ExprClosure(_)
                    | Node::ExprArrowFunction(_)
            ) {
                changed |= process_scope(arena, node);
            }
            true
        });
        changed
    }
}

/// Drops the key of every keyed foreach of the scope that Rector finds unused: its body does not mention it, nor do
/// the statements after the loop, those after each block around it, and the whole of a loop around such a block.
/// A mention before the loop does not count, unless it binds the key by reference. Like Rector, which runs again on
/// a changed file, a key it drops no longer counts for an earlier loop. Returns whether it dropped any.
fn process_scope<'a>(arena: &'a Arena, scope: &mut Node<'a>) -> bool {
    let mut droppable: HashMap<usize, String> = HashMap::new();
    {
        if has_dynamic_access(scope) {
            return false;
        }
        let mut loops = Vec::new();
        if let Some(statements) = scope_statements(scope) {
            collect_loops(scope, Block::Other, statements, &[], &[], &mut loops);
        }
        let mut dropped_keys = HashSet::new();
        loop {
            let mut dropped_any = false;
            for (node, after) in &loops {
                let Node::StmtForeach(foreach) = node else {
                    continue;
                };
                let Some(name) = key_name(foreach) else {
                    continue;
                };
                if droppable.contains_key(&node_id(node))
                    || drop_would_lose_comment(foreach)
                    || binds_by_reference(scope, name)
                {
                    continue;
                }
                let used = |within: &Node<'_>| mentions(within, name, node_id(node), &dropped_keys);
                if foreach.stmt.as_ref().is_some_and(used) || after.iter().any(|later| used(later)) {
                    continue;
                }
                droppable.insert(node_id(node), name.to_string());
                if let Some(key) = foreach.key.as_ref() {
                    dropped_keys.insert(node_id(key));
                }
                dropped_any = true;
            }
            if !dropped_any {
                break;
            }
        }
    }
    if droppable.is_empty() {
        return false;
    }
    let mut changed = false;
    nodewalk::inspect_mut(scope, &mut |node| {
        if let Some(name) = droppable.get(&node_id(node))
            && let Node::StmtForeach(foreach) = node
        {
            drop_key(arena, foreach);
            drop_key_var_tag(arena, foreach, name);
            changed = true;
        }
        true
    });
    changed
}

/// Whether the scope reaches variables by a runtime name: compact(), $$name, eval or include.
fn has_dynamic_access(scope: &Node<'_>) -> bool {
    let mut dynamic_access = false;
    nodewalk::inspect(scope, &mut |node| {
        dynamic_access |= match node {
            Node::ExprFunctionCall(call) => funccall::single_name_part(call.function.as_ref()).is_some_and(|part| {
                DYNAMIC_ACCESS_FUNCTIONS.contains(&nodeutil::text(part.value).to_lowercase().as_str())
            }),
            Node::ExprEval(_)
            | Node::ExprInclude(_)
            | Node::ExprIncludeOnce(_)
            | Node::ExprRequire(_)
            | Node::ExprRequireOnce(_) => true,
            Node::ExprVariable(variable) => nodeutil::identifier_name(variable.name.as_ref()).is_none(),
            _ => false,
        };
        !dynamic_access
    });
    dynamic_access
}

/// The statements of a scope.
fn scope_statements<'t, 'a>(scope: &'t Node<'a>) -> Option<&'t [Node<'a>]> {
    match scope {
        Node::Root(root) => root.stmts.as_deref(),
        Node::StmtFunction(function) => function.stmts.as_deref(),
        Node::StmtClassMethod(method) => method.stmt.as_ref().map(body_statements),
        Node::ExprClosure(closure) => closure.stmts.as_deref(),
        _ => None,
    }
}

/// How Rector reads on past a block once it ends: a loop runs again as a whole, an `if` goes on after the whole
/// `if`, any other block with the nodes after it in its parent.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Block {
    Loop,
    If,
    Other,
}

/// Collects each foreach of the statements of a block with the nodes Rector checks after it: `inherited` from the
/// blocks around, then the statements after it and the `tail` of the block, the catches and finally of a try.
fn collect_loops<'t, 'a>(
    owner: &'t Node<'a>,
    block: Block,
    statements: &'t [Node<'a>],
    tail: &[&'t Node<'a>],
    inherited: &[&'t Node<'a>],
    loops: &mut Vec<(&'t Node<'a>, Vec<&'t Node<'a>>)>,
) {
    for (index, statement) in statements.iter().enumerate() {
        let after: Vec<&Node<'a>> = statements[index + 1..].iter().chain(tail.iter().copied()).collect();
        if matches!(statement, Node::StmtForeach(foreach) if foreach.key.is_some()) {
            loops.push((
                statement,
                inherited.iter().copied().chain(after.iter().copied()).collect(),
            ));
        }
        let mut inner = inherited.to_vec();
        match block {
            Block::Loop => inner.push(owner),
            Block::If => {}
            Block::Other => inner.extend(after),
        }
        collect_nested_loops(statement, &inner, loops);
    }
}

/// Collects the foreach loops in the blocks of a statement, `inherited` holding the nodes checked after it.
fn collect_nested_loops<'t, 'a>(
    statement: &'t Node<'a>,
    inherited: &[&'t Node<'a>],
    loops: &mut Vec<(&'t Node<'a>, Vec<&'t Node<'a>>)>,
) {
    let body = |stmt: &'t Option<Node<'a>>| stmt.as_ref().map(body_statements).unwrap_or_default();
    match statement {
        Node::StmtForeach(foreach) => collect_loops(statement, Block::Loop, body(&foreach.stmt), &[], inherited, loops),
        Node::StmtFor(for_statement) => {
            collect_loops(statement, Block::Loop, body(&for_statement.stmt), &[], inherited, loops)
        }
        Node::StmtWhile(while_statement) => collect_loops(
            statement,
            Block::Loop,
            body(&while_statement.stmt),
            &[],
            inherited,
            loops,
        ),
        Node::StmtDo(do_statement) => {
            collect_loops(statement, Block::Loop, body(&do_statement.stmt), &[], inherited, loops)
        }
        Node::StmtIf(if_statement) => {
            collect_loops(statement, Block::If, body(&if_statement.stmt), &[], inherited, loops);
            for branch in if_statement.else_if.iter().flatten() {
                if let Node::StmtElseIf(else_if) = branch {
                    collect_loops(branch, Block::Other, body(&else_if.stmt), &[], inherited, loops);
                }
            }
            if let Some(branch @ Node::StmtElse(else_branch)) = if_statement.r#else.as_ref() {
                collect_loops(branch, Block::Other, body(&else_branch.stmt), &[], inherited, loops);
            }
        }
        Node::StmtTry(try_statement) => {
            let handlers: Vec<&Node<'a>> = try_statement
                .catches
                .iter()
                .flatten()
                .chain(try_statement.finally.as_ref())
                .collect();
            let statements = try_statement.stmts.as_deref().unwrap_or_default();
            collect_loops(statement, Block::Other, statements, &handlers, inherited, loops);
            for (index, handler) in handlers.iter().enumerate() {
                let statements = match handler {
                    Node::StmtCatch(catch) => catch.stmts.as_deref(),
                    Node::StmtFinally(finally) => finally.stmts.as_deref(),
                    _ => None,
                };
                let outer: Vec<&Node<'a>> = inherited.iter().chain(&handlers[index + 1..]).copied().collect();
                collect_loops(
                    handler,
                    Block::Other,
                    statements.unwrap_or_default(),
                    &[],
                    &outer,
                    loops,
                );
            }
        }
        Node::StmtSwitch(switch) => {
            let cases: Vec<&Node<'a>> = switch.cases.iter().flatten().collect();
            for (index, case) in cases.iter().enumerate() {
                let statements = match case {
                    Node::StmtCase(case) => case.stmts.as_deref(),
                    Node::StmtDefault(default) => default.stmts.as_deref(),
                    _ => None,
                };
                let outer: Vec<&Node<'a>> = inherited.iter().chain(&cases[index + 1..]).copied().collect();
                collect_loops(case, Block::Other, statements.unwrap_or_default(), &[], &outer, loops);
            }
        }
        Node::StmtStmtList(list) => collect_loops(
            statement,
            Block::Other,
            list.stmts.as_deref().unwrap_or_default(),
            &[],
            inherited,
            loops,
        ),
        Node::StmtDeclare(declare) => {
            collect_loops(statement, Block::Other, body(&declare.stmt), &[], inherited, loops)
        }
        Node::StmtNamespace(namespace) => collect_loops(
            statement,
            Block::Other,
            namespace.stmts.as_deref().unwrap_or_default(),
            &[],
            inherited,
            loops,
        ),
        _ => {}
    }
}

/// Whether the node mentions the variable, its name compared case-insensitively as Rector does, outside the
/// foreach `skipped` and the keys already dropped.
fn mentions(node: &Node<'_>, name: &str, skipped: usize, dropped_keys: &HashSet<usize>) -> bool {
    let bare = name.strip_prefix('$').unwrap_or(name);
    let mut found = false;
    nodewalk::inspect(node, &mut |child| {
        if node_id(child) == skipped || dropped_keys.contains(&node_id(child)) {
            return false;
        }
        found |= match child {
            Node::ExprVariable(variable) => {
                nodeutil::identifier_name(variable.name.as_ref()).is_some_and(|own| own.eq_ignore_ascii_case(name))
            }
            Node::ScalarEncapsedStringVar(variable) => {
                nodeutil::identifier_name(variable.name.as_ref()).is_some_and(|own| own.eq_ignore_ascii_case(bare))
            }
            _ => false,
        };
        !found
    });
    found
}

/// Whether the scope binds the variable by reference, so that the loop writes through its key what another place
/// reads: a by-reference parameter, `global`, `static`, `&$name`, or an argument a native function or method takes
/// by reference. Rector drops such a key too, which breaks the code.
fn binds_by_reference(scope: &Node<'_>, name: &str) -> bool {
    let is_named = |node: Option<&Node<'_>>| match node {
        Some(Node::ExprVariable(variable)) => nodeutil::identifier_name(variable.name.as_ref()) == Some(name),
        _ => false,
    };
    let passed_by_reference = |args: Option<&[Node<'_>]>, takes: &dyn Fn(Option<usize>) -> bool| {
        args.unwrap_or_default()
            .iter()
            .enumerate()
            .any(|(index, argument)| match argument {
                Node::Argument(argument) if is_named(argument.expr.as_ref()) => {
                    takes(argument.name.is_none().then_some(index))
                }
                _ => false,
            })
    };
    let native_method = |method: Option<&Node<'_>>, position: Option<usize>| {
        nodeutil::identifier_name(method).is_some_and(|name| nativeclass::any_method_takes_by_reference(name, position))
    };
    let mut binds = false;
    nodewalk::inspect(scope, &mut |node| {
        binds |= match node {
            Node::Parameter(parameter) => parameter.ampersand_tkn.is_some() && is_named(parameter.var.as_ref()),
            Node::StmtGlobal(global) => global.vars.iter().flatten().any(|var| is_named(Some(var))),
            Node::StmtStaticVar(static_var) => is_named(static_var.var.as_ref()),
            Node::ExprAssignReference(assign) => is_named(assign.var.as_ref()) || is_named(assign.expr.as_ref()),
            Node::ExprClosureUse(closure_use) => {
                closure_use.ampersand_tkn.is_some() && is_named(closure_use.var.as_ref())
            }
            Node::ExprArrayItem(item) => item.ampersand_tkn.is_some() && is_named(item.val.as_ref()),
            Node::StmtForeach(foreach) => foreach.ampersand_tkn.is_some() && is_named(foreach.var.as_ref()),
            Node::ExprMethodCall(call) => passed_by_reference(call.args.as_deref(), &|position| {
                native_method(call.method.as_ref(), position)
            }),
            Node::ExprNullsafeMethodCall(call) => passed_by_reference(call.args.as_deref(), &|position| {
                native_method(call.method.as_ref(), position)
            }),
            Node::ExprStaticCall(call) => passed_by_reference(call.args.as_deref(), &|position| {
                native_method(call.call.as_ref(), position)
            }),
            Node::ExprFunctionCall(call) => {
                let parameters = funccall::single_name_part(call.function.as_ref())
                    .and_then(|part| nativefunction::parameters(nodeutil::text(part.value)))
                    .unwrap_or_default();
                passed_by_reference(call.args.as_deref(), &|position| {
                    parameters.iter().enumerate().any(|(index, parameter)| {
                        parameter.by_reference
                            && position
                                .is_none_or(|position| index == position || (parameter.variadic && index < position))
                    })
                })
            }
            _ => false,
        };
        !binds
    });
    binds
}

/// The plain variable name a foreach binds its key to.
fn key_name<'a>(foreach: &StmtForeach<'a>) -> Option<&'a str> {
    let Some(Node::ExprVariable(variable)) = foreach.key.as_ref() else {
        return None;
    };
    nodeutil::identifier_name(variable.name.as_ref())
}

/// Removes the key and its `=>`, moving the whitespace that followed `as`
/// onto whatever now comes first - the ampersand of a by-reference value,
/// otherwise the value variable.
fn drop_key<'a>(arena: &'a Arena, foreach: &mut StmtForeach<'a>) {
    if let Some(key_leading) = foreach.key.as_ref().and_then(nodewalk::leading_token) {
        let trivia = key_leading.free_floating;
        if let Some(ampersand) = foreach.ampersand_tkn {
            foreach.ampersand_tkn = Some(tokens::with_trivia(arena, ampersand, trivia));
        } else if let Some(var) = foreach.var.as_mut() {
            nodewalk::set_leading_trivia(arena, var, trivia);
        }
    }
    foreach.key = None;
    foreach.double_arrow_tkn = None;
}

/// Removes a `@var Type $key` line for the dropped key from the docblock above
/// the foreach, and the whole docblock once nothing is left in it.
fn drop_key_var_tag<'a>(arena: &'a Arena, foreach: &mut StmtForeach<'a>, name: &str) {
    let Some((doc_index, comment)) = docblock::doc_comment(foreach.foreach_tkn) else {
        return;
    };
    let lines: Vec<&str> = comment.split('\n').collect();
    let kept: Vec<&str> = lines
        .iter()
        .copied()
        .filter(|line| !is_key_var_line(line, name))
        .collect();
    if kept.len() == lines.len() {
        return;
    }
    let pruned = docblock::tidy(&kept.join("\n"));
    if let Some(carrier) = foreach.foreach_tkn.as_mut() {
        docblock::update(arena, carrier, doc_index, &pruned);
    }
}

/// Whether a docblock line is just `@var Type $name`. A line that also opens
/// or closes a multi-line docblock only matches when it is the whole
/// single-line docblock.
fn is_key_var_line(line: &str, name: &str) -> bool {
    let trimmed = line.trim();
    let opens = trimmed.starts_with("/*");
    let closes = trimmed.ends_with("*/");
    if opens != closes {
        return false;
    }
    let trimmed = trimmed.strip_prefix("/**").unwrap_or(trimmed);
    let trimmed = trimmed.strip_suffix("*/").unwrap_or(trimmed);
    let trimmed = trimmed.strip_prefix('*').unwrap_or(trimmed);
    let fields: Vec<&str> = trimmed.split_whitespace().collect();
    fields.len() == 3 && fields[0] == "@var" && fields[2] == name
}

/// Whether removing the key would discard a comment on the dropped `=>` or on
/// the overwritten whitespace before the value.
fn drop_would_lose_comment(foreach: &StmtForeach<'_>) -> bool {
    let overwritten = foreach
        .ampersand_tkn
        .or_else(|| foreach.var.as_ref().and_then(nodewalk::leading_token));
    token_has_comment(foreach.double_arrow_tkn) || token_has_comment(overwritten)
}

fn token_has_comment(carrier: Option<&Token<'_>>) -> bool {
    carrier
        .and_then(|carrier| carrier.free_floating)
        .unwrap_or_default()
        .iter()
        .any(|trivia| trivia.id == TokenId::T_COMMENT || trivia.id == TokenId::T_DOC_COMMENT)
}

#[cfg(test)]
mod tests {
    use super::RemoveUnusedForeachKey;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveUnusedForeachKey, source, expected);
    }

    #[test]
    fn drops_a_key_the_body_never_reads() {
        check(
            r#"<?php foreach ($items as $key => $value) { echo $value; }"#,
            r#"<?php foreach ($items as $value) { echo $value; }"#,
        );
    }

    #[test]
    fn drops_a_key_the_body_never_reads_tight_spacing() {
        check(
            r#"<?php foreach ($items as $key=>$value) { echo $value; }"#,
            r#"<?php foreach ($items as $value) { echo $value; }"#,
        );
    }

    #[test]
    fn keeps_the_ampersand_of_a_by_reference_value() {
        check(
            r#"<?php foreach ($items as $key => &$value) { $value++; }"#,
            r#"<?php foreach ($items as &$value) { $value++; }"#,
        );
    }

    #[test]
    fn keeps_a_key_read_in_the_body() {
        check(
            r#"<?php foreach ($items as $key => $value) { echo $key; }"#,
            r#"<?php foreach ($items as $key => $value) { echo $key; }"#,
        );
    }

    #[test]
    fn keeps_a_key_read_after_the_loop_in_the_same_scope() {
        check(
            r#"<?php function run($items) { foreach ($items as $key => $value) { echo $value; } return $key; }"#,
            r#"<?php function run($items) { foreach ($items as $key => $value) { echo $value; } return $key; }"#,
        );
    }

    #[test]
    fn drops_a_key_only_read_before_the_loop() {
        check(
            r#"<?php function run($items, $key) { echo $key; foreach ($items as $key => $value) { echo $value; } }"#,
            r#"<?php function run($items, $key) { echo $key; foreach ($items as $value) { echo $value; } }"#,
        );
    }

    #[test]
    fn drops_a_key_an_earlier_loop_reads_and_both_keys_no_later_code_reads() {
        check(
            "<?php function run($a, $b, $c) {\n    foreach ($a as $k => $v) { echo $k; }\n    foreach ($b as $k => $v) { echo $v; }\n    foreach ($c as $i => $v) { echo $v; }\n    foreach ($c as $i => $v) { echo $v; }\n}",
            "<?php function run($a, $b, $c) {\n    foreach ($a as $k => $v) { echo $k; }\n    foreach ($b as $v) { echo $v; }\n    foreach ($c as $v) { echo $v; }\n    foreach ($c as $v) { echo $v; }\n}",
        );
    }

    #[test]
    fn keeps_a_key_bound_by_reference_before_the_loop() {
        check(
            "<?php function run($items, \\PDOStatement $statement) {\n    $statement->bindParam(':id', $id);\n    foreach ($items as $id => $item) { $statement->execute(); }\n    $log = function () use (&$line) { return $line; };\n    foreach ($items as $line => $item) { $log(); }\n    preg_match('/a/', 'a', $matches);\n    foreach ($items as $matches => $item) { echo $item; }\n}",
            "<?php function run($items, \\PDOStatement $statement) {\n    $statement->bindParam(':id', $id);\n    foreach ($items as $id => $item) { $statement->execute(); }\n    $log = function () use (&$line) { return $line; };\n    foreach ($items as $line => $item) { $log(); }\n    preg_match('/a/', 'a', $matches);\n    foreach ($items as $matches => $item) { echo $item; }\n}",
        );
    }

    #[test]
    fn reads_the_whole_loop_around_the_block_of_the_foreach() {
        check(
            "<?php function run($rows, $c) {\n    foreach ($rows as $row) {\n        echo $k ?? 1;\n        if ($c) { foreach ($row as $k => $v) { echo $v; } }\n        echo $i ?? 1;\n        foreach ($row as $i => $v) { echo $v; }\n    }\n}",
            "<?php function run($rows, $c) {\n    foreach ($rows as $row) {\n        echo $k ?? 1;\n        if ($c) { foreach ($row as $k => $v) { echo $v; } }\n        echo $i ?? 1;\n        foreach ($row as $v) { echo $v; }\n    }\n}",
        );
    }

    #[test]
    fn reads_later_catches_and_cases_but_not_other_branches() {
        check(
            "<?php function run($rows, $c) {\n    try { foreach ($rows as $k => $v) { echo $v; } } catch (\\Exception $e) { echo $k; }\n    switch ($c) { case 1: foreach ($rows as $i => $v) { echo $v; } break; default: echo $i; }\n    if ($c) { foreach ($rows as $j => $v) { echo $v; } } else { echo $j; }\n}",
            "<?php function run($rows, $c) {\n    try { foreach ($rows as $k => $v) { echo $v; } } catch (\\Exception $e) { echo $k; }\n    switch ($c) { case 1: foreach ($rows as $i => $v) { echo $v; } break; default: echo $i; }\n    if ($c) { foreach ($rows as $v) { echo $v; } } else { echo $j; }\n}",
        );
    }

    #[test]
    fn keeps_a_key_read_later_in_another_letter_case_or_inside_a_string() {
        check(
            r#"<?php function run($rows) { foreach ($rows as $k => $v) { echo $v; } foreach ($rows as $i => $v) { echo $v; } echo $K, "${i}"; }"#,
            r#"<?php function run($rows) { foreach ($rows as $k => $v) { echo $v; } foreach ($rows as $i => $v) { echo $v; } echo $K, "${i}"; }"#,
        );
    }

    #[test]
    fn keeps_a_key_captured_by_a_nested_closure() {
        check(
            r#"<?php function run($items) { foreach ($items as $key => $value) { $log = function () use ($key) { return $key; }; } }"#,
            r#"<?php function run($items) { foreach ($items as $key => $value) { $log = function () use ($key) { return $key; }; } }"#,
        );
    }

    #[test]
    fn keeps_a_key_read_by_a_nested_arrow_function() {
        check(
            r#"<?php function run($items) { foreach ($items as $key => $value) { $fn = fn() => $key; } }"#,
            r#"<?php function run($items) { foreach ($items as $key => $value) { $fn = fn() => $key; } }"#,
        );
    }

    #[test]
    fn drops_keys_of_two_independent_methods_sharing_a_name() {
        check(
            r#"<?php class C { function a($items) { foreach ($items as $key => $value) { echo $value; } } function b($rows) { foreach ($rows as $key => $row) { echo $row; } } }"#,
            r#"<?php class C { function a($items) { foreach ($items as $value) { echo $value; } } function b($rows) { foreach ($rows as $row) { echo $row; } } }"#,
        );
    }

    #[test]
    fn keeps_a_key_read_by_a_later_foreach_in_the_same_scope() {
        check(
            r#"<?php function run($first, $second) { foreach ($first as $key => $value) { echo $value; } foreach ($second as $row) { echo $key; } }"#,
            r#"<?php function run($first, $second) { foreach ($first as $key => $value) { echo $value; } foreach ($second as $row) { echo $key; } }"#,
        );
    }

    #[test]
    fn keeps_a_key_used_in_a_nested_foreach_body() {
        check(
            r#"<?php foreach ($rows as $key => $row) { foreach ($row as $inner) { echo $key; } }"#,
            r#"<?php foreach ($rows as $key => $row) { foreach ($row as $inner) { echo $key; } }"#,
        );
    }

    #[test]
    fn leaves_a_foreach_without_a_key_untouched() {
        check(
            r#"<?php foreach ($items as $value) { echo $value; }"#,
            r#"<?php foreach ($items as $value) { echo $value; }"#,
        );
    }

    #[test]
    fn keeps_a_key_when_a_comment_sits_before_the_value() {
        check(
            r#"<?php foreach ($items as $key => /* the value */ $value) { echo $value; }"#,
            r#"<?php foreach ($items as $key => /* the value */ $value) { echo $value; }"#,
        );
    }

    #[test]
    fn keeps_a_key_read_through_compact() {
        check(
            r#"<?php function run($items) { foreach ($items as $key => $value) { save(compact('key', 'value')); } }"#,
            r#"<?php function run($items) { foreach ($items as $key => $value) { save(compact('key', 'value')); } }"#,
        );
    }

    #[test]
    fn keeps_a_key_read_through_a_nested_compact_array() {
        check(
            r#"<?php function run($items) { foreach ($items as $key => $value) { save(compact(['key'], 'value')); } }"#,
            r#"<?php function run($items) { foreach ($items as $key => $value) { save(compact(['key'], 'value')); } }"#,
        );
    }

    #[test]
    fn keeps_a_key_when_the_scope_reads_get_defined_vars() {
        check(
            r#"<?php function run($items) { foreach ($items as $key => $value) { echo $value; } return get_defined_vars(); }"#,
            r#"<?php function run($items) { foreach ($items as $key => $value) { echo $value; } return get_defined_vars(); }"#,
        );
    }

    #[test]
    fn keeps_a_key_when_the_scope_reads_a_variable_variable() {
        check(
            r#"<?php function run($items, $name) { foreach ($items as $key => $value) { echo $$name; } }"#,
            r#"<?php function run($items, $name) { foreach ($items as $key => $value) { echo $$name; } }"#,
        );
    }

    #[test]
    fn keeps_a_key_when_the_scope_includes_a_file() {
        check(
            r#"<?php function run($items) { foreach ($items as $key => $value) { include 'row.php'; } }"#,
            r#"<?php function run($items) { foreach ($items as $key => $value) { include 'row.php'; } }"#,
        );
    }

    #[test]
    fn drops_a_key_when_compact_sits_in_another_method() {
        check(
            r#"<?php class C { function a($items) { foreach ($items as $key => $value) { echo $value; } } function b($key) { return compact('key'); } }"#,
            r#"<?php class C { function a($items) { foreach ($items as $value) { echo $value; } } function b($key) { return compact('key'); } }"#,
        );
    }

    #[test]
    fn drops_the_var_tag_of_a_dropped_key() {
        check(
            "<?php\n/**\n * @var int $key\n * @var string $value\n */\nforeach ($items as $key => $value) { echo $value; }",
            "<?php\n/**\n * @var string $value\n */\nforeach ($items as $value) { echo $value; }",
        );
    }

    #[test]
    fn drops_a_single_line_docblock_holding_only_the_var_tag_of_a_dropped_key() {
        check(
            "<?php\n/** @var int $key */\nforeach ($items as $key => $value) { echo $value; }",
            "<?php\nforeach ($items as $value) { echo $value; }",
        );
    }

    #[test]
    fn drops_an_unread_key_even_when_the_value_is_read_as_an_array_element() {
        check(
            r#"<?php foreach ($items as $key => $value) { $out[] = $value; }"#,
            r#"<?php foreach ($items as $value) { $out[] = $value; }"#,
        );
    }
}
