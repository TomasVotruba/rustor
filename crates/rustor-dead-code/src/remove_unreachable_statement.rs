//! Drops the statements that follow one which always leaves the block: a
//! `return`, `break`, `continue`, `throw`, `exit`, an if/else, try or switch
//! whose every branch ends in one, or an infinite loop with no `break`. The
//! tail is only dropped when nothing in it can still be reached by other
//! means, such as a `goto` label, a hoisted declaration or inline HTML, no
//! `yield` in it makes the function a generator, and no comment in it would
//! be lost.

use php_parser::ast::{Node, StmtIf, StmtSwitch, StmtTry, Vec};
use php_parser::visitor::walk_mut::walk_mut;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::blankline::collapse_before;
use rustor_base::rule::internal::nodewalk::{comment_text, inspect};

/// Removes the statements that follow an unconditional exit from a block.
pub struct RemoveUnreachableStatement;

impl Rule for RemoveUnreachableStatement {
    fn name(&self) -> &'static str {
        "remove-unreachable-statement"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        walk_mut(root, &mut |node| {
            if let Some(Some(statements)) = statements_mut(node)
                && trim(statements)
            {
                changed = true;
                // one statement for two, as an unwrapped `if` and the tail it ends: php-parser inserts it
                if let Some(last) = statements.last_mut()
                    && context.is_replacement(last)
                {
                    collapse_before(context.arena, last);
                }
            }
        });
        changed
    }
}

/// The statement list of a node owning one, class bodies aside.
fn statements_mut<'t, 'a>(node: &'t mut Node<'a>) -> Option<&'t mut Option<Vec<'a, Node<'a>>>> {
    Some(match node {
        Node::Root(n) => &mut n.stmts,
        Node::StmtStmtList(n) => &mut n.stmts,
        Node::StmtFunction(n) => &mut n.stmts,
        Node::ExprClosure(n) => &mut n.stmts,
        Node::StmtNamespace(n) => &mut n.stmts,
        Node::StmtCase(n) => &mut n.stmts,
        Node::StmtDefault(n) => &mut n.stmts,
        Node::StmtTry(n) => &mut n.stmts,
        Node::StmtCatch(n) => &mut n.stmts,
        Node::StmtFinally(n) => &mut n.stmts,
        _ => return None,
    })
}

/// Cuts the list after its first terminating statement, unless the tail must
/// stay.
fn trim(statements: &mut Vec<'_, Node<'_>>) -> bool {
    let Some(index) = (0..statements.len().saturating_sub(1)).find(|&index| is_terminating(&statements[index])) else {
        return false;
    };
    if is_removable_tail(&statements[index + 1..]) {
        statements.truncate(index + 1);
        return true;
    }
    false
}

/// Whether every statement of an unreachable tail can go without changing
/// what the program does or losing a comment.
fn is_removable_tail(tail: &[Node<'_>]) -> bool {
    tail.iter().all(|statement| {
        // hoisted declarations stay callable, compile-time statements still
        // apply, inline HTML and a closing `?>` are output, not dead code
        !matches!(
            statement,
            Node::StmtInlineHtml(_)
                | Node::StmtNop(_)
                | Node::StmtHaltCompiler(_)
                | Node::StmtClass(_)
                | Node::StmtInterface(_)
                | Node::StmtTrait(_)
                | Node::StmtEnum(_)
                | Node::StmtFunction(_)
                | Node::StmtNamespace(_)
                | Node::StmtUseList(_)
                | Node::StmtGroupUseList(_)
                | Node::StmtDeclare(_)
        ) && comment_text(statement).is_empty()
            && !contains_jump_target(statement)
            // a yield makes the function a generator, even when never reached
            && !find_in_scope(Some(statement), &|candidate| {
                matches!(candidate, Node::ExprYield(_) | Node::ExprYieldFrom(_))
            })
    })
}

/// Whether control never falls through past a statement.
fn is_terminating(statement: &Node<'_>) -> bool {
    match statement {
        Node::StmtReturn(_) | Node::StmtBreak(_) | Node::StmtContinue(_) | Node::StmtThrow(_) | Node::StmtGoto(_) => {
            true
        }
        Node::StmtExpression(node) => is_exit_or_throw(node.expr.as_ref()),
        Node::StmtIf(node) => is_terminated_if(node),
        Node::StmtTry(node) => is_terminated_try(node),
        Node::StmtSwitch(node) => is_terminated_switch(node),
        Node::StmtWhile(node) => is_always_true(node.cond.as_ref()) && !contains_escape(node.stmt.as_ref(), false),
        Node::StmtDo(node) => is_always_true(node.cond.as_ref()) && !contains_escape(node.stmt.as_ref(), false),
        Node::StmtFor(node) => {
            if let Some(last) = node.cond.as_deref().unwrap_or_default().last()
                && !is_always_true(Some(last))
            {
                return false;
            }
            !contains_escape(node.stmt.as_ref(), false)
        }
        _ => false,
    }
}

fn is_exit_or_throw(expr: Option<&Node<'_>>) -> bool {
    matches!(expr, Some(Node::ExprExit(_) | Node::ExprThrow(_)))
}

/// Whether a branch body ends in a statement that leaves the function: a
/// return, throw, exit or an infinite loop. A trailing `break` or `continue`
/// may only leave the enclosing loop.
fn ends_block(body: Option<&Node<'_>>) -> bool {
    ends_statements(block_statements(body))
}

fn ends_statements(mut statements: &[Node<'_>]) -> bool {
    while let [rest @ .., Node::StmtNop(_)] = statements {
        statements = rest;
    }
    match statements.last() {
        Some(Node::StmtReturn(_) | Node::StmtThrow(_)) => true,
        Some(Node::StmtExpression(last)) => is_exit_or_throw(last.expr.as_ref()),
        Some(last @ (Node::StmtWhile(_) | Node::StmtDo(_) | Node::StmtFor(_))) => is_terminating(last),
        _ => false,
    }
}

fn is_terminated_if(node: &StmtIf<'_>) -> bool {
    let Some(Node::StmtElse(else_node)) = &node.r#else else {
        return false;
    };
    if !ends_block(else_node.stmt.as_ref()) || !ends_block(node.stmt.as_ref()) {
        return false;
    }
    node.else_if.iter().flatten().all(|else_if| match else_if {
        Node::StmtElseIf(else_if) => ends_block(else_if.stmt.as_ref()),
        _ => false,
    })
}

fn is_terminated_try(node: &StmtTry<'_>) -> bool {
    if let Some(Node::StmtFinally(finally)) = &node.finally
        && ends_statements(finally.stmts.as_deref().unwrap_or_default())
    {
        return true;
    }
    let catches_end = node.catches.iter().flatten().all(|catch| match catch {
        Node::StmtCatch(catch) => ends_statements(catch.stmts.as_deref().unwrap_or_default()),
        _ => false,
    });
    catches_end && ends_statements(node.stmts.as_deref().unwrap_or_default())
}

/// Whether a switch with a default leaves the function from every case and
/// holds no jump that could land after it.
fn is_terminated_switch(node: &StmtSwitch<'_>) -> bool {
    let cases = node.cases.as_deref().unwrap_or_default();
    let mut has_default = false;
    for (index, case) in cases.iter().enumerate() {
        let statements = match case {
            Node::StmtCase(case) => case.stmts.as_deref().unwrap_or_default(),
            Node::StmtDefault(case) => {
                has_default = true;
                case.stmts.as_deref().unwrap_or_default()
            }
            _ => return false,
        };
        if statements
            .iter()
            .any(|statement| contains_escape(Some(statement), true))
        {
            return false;
        }
        if statements.is_empty() && index + 1 < cases.len() {
            continue;
        }
        if !ends_statements(statements) {
            return false;
        }
    }
    has_default
}

/// Whether a loop condition is the literal true or a non-zero integer.
fn is_always_true(cond: Option<&Node<'_>>) -> bool {
    match cond {
        Some(Node::ExprConstFetch(node)) => {
            let Some(Node::Name(name)) = &node.r#const else {
                return false;
            };
            matches!(
                name.parts.as_deref().unwrap_or_default(),
                [Node::NamePart(part)] if matches!(part.value, Some(b"true" | b"TRUE" | b"True"))
            )
        }
        Some(Node::ScalarLnumber(node)) => {
            parse_int(std::str::from_utf8(node.value.unwrap_or_default()).unwrap_or_default())
                .is_some_and(|value| value != 0)
        }
        _ => false,
    }
}

/// Parses an integer literal the way Go's `strconv.ParseInt(text, 0, 64)`
/// does: a `0x`, `0o` or `0b` prefix, or a leading `0` for octal, and
/// underscores only between digits.
fn parse_int(text: &str) -> Option<i64> {
    if !underscores_ok(text) {
        return None;
    }
    let lower = text.to_ascii_lowercase();
    let (digits, radix) = if let Some(rest) = lower.strip_prefix("0x") {
        (rest, 16)
    } else if let Some(rest) = lower.strip_prefix("0o") {
        (rest, 8)
    } else if let Some(rest) = lower.strip_prefix("0b") {
        (rest, 2)
    } else if lower.len() > 1 && lower.starts_with('0') {
        (&lower[1..], 8)
    } else {
        (lower.as_str(), 10)
    };
    let digits = digits.replace('_', "");
    if digits.is_empty() || digits.starts_with(['+', '-']) {
        return None;
    }
    i64::from_str_radix(&digits, radix).ok()
}

/// Go's rule for underscores in a base-prefixed literal: each one separates
/// digits, the base prefix counting as a digit.
fn underscores_ok(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut saw = b'^';
    let mut index = 0;
    let mut hex = false;
    if bytes.len() >= 2 && bytes[0] == b'0' && matches!(bytes[1].to_ascii_lowercase(), b'b' | b'o' | b'x') {
        index = 2;
        saw = b'0';
        hex = bytes[1].eq_ignore_ascii_case(&b'x');
    }
    for &byte in &bytes[index..] {
        if byte.is_ascii_digit() || (hex && byte.to_ascii_lowercase().is_ascii_hexdigit()) {
            saw = b'0';
            continue;
        }
        if byte == b'_' {
            if saw != b'0' {
                return false;
            }
            saw = b'_';
            continue;
        }
        if saw == b'_' {
            return false;
        }
        saw = b'!';
    }
    saw != b'_'
}

/// The statements of a branch body, braced or not.
fn block_statements<'t, 'a>(body: Option<&'t Node<'a>>) -> &'t [Node<'a>] {
    match body {
        None => &[],
        Some(Node::StmtStmtList(list)) => list.stmts.as_deref().unwrap_or_default(),
        Some(body) => std::slice::from_ref(body),
    }
}

/// Whether a subtree holds a `break` or `goto` - and a `continue` too when
/// with_continue is set - outside any nested function or class.
fn contains_escape(node: Option<&Node<'_>>, with_continue: bool) -> bool {
    find_in_scope(node, &|candidate| match candidate {
        Node::StmtBreak(_) | Node::StmtGoto(_) => true,
        Node::StmtContinue(_) => with_continue,
        _ => false,
    })
}

/// Whether a subtree declares a `goto` label in the current function.
fn contains_jump_target(node: &Node<'_>) -> bool {
    find_in_scope(Some(node), &|candidate| matches!(candidate, Node::StmtLabel(_)))
}

/// Whether any node of a subtree matches, without entering nested functions,
/// closures, arrow functions or classes.
fn find_in_scope(node: Option<&Node<'_>>, matches_node: &dyn Fn(&Node<'_>) -> bool) -> bool {
    let Some(node) = node else {
        return false;
    };
    let mut found = false;
    inspect(node, &mut |candidate| {
        if found {
            return false;
        }
        if matches_node(candidate) {
            found = true;
            return false;
        }
        !matches!(
            candidate,
            Node::StmtFunction(_)
                | Node::StmtClassMethod(_)
                | Node::ExprClosure(_)
                | Node::ExprArrowFunction(_)
                | Node::StmtClass(_)
                | Node::StmtInterface(_)
                | Node::StmtTrait(_)
                | Node::StmtEnum(_)
        )
    });
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn skips_a_yield_in_a_generator() {
        let source = r"<?php
final class SkipYieldInGenerator
{
    public function emptyGenerator(): \Generator
    {
        return;
        yield;
    }

    public function yieldFrom(): iterable
    {
        throw new \LogicException('Not supported');

        yield from [];
    }

    public function nested(): iterable
    {
        return;

        if (mt_rand(0, 1)) {
            $value = yield 1;
        }
    }
}";
        assert_rule(&RemoveUnreachableStatement, source, source);
    }

    #[test]
    fn drops_a_yield_in_a_nested_closure() {
        assert_rule(
            &RemoveUnreachableStatement,
            r"<?php
final class YieldInNestedClosure
{
    public function run(): array
    {
        return [];

        $items = function () {
            yield 1;
        };
    }
}",
            r"<?php
final class YieldInNestedClosure
{
    public function run(): array
    {
        return [];
    }
}",
        );
    }

    #[test]
    fn drops_statements_after_a_return() {
        assert_rule(
            &RemoveUnreachableStatement,
            "<?php\nfunction run()\n{\n    return 5;\n\n    $removeMe = 10;\n    echo $removeMe;\n}",
            "<?php\nfunction run()\n{\n    return 5;\n}",
        );
    }

    #[test]
    fn drops_statements_after_a_throw() {
        assert_rule(
            &RemoveUnreachableStatement,
            "<?php\nfunction run()\n{\n    throw new Exception();\n    $removeMe = 10;\n}",
            "<?php\nfunction run()\n{\n    throw new Exception();\n}",
        );
    }

    #[test]
    fn drops_statements_after_exit() {
        assert_rule(
            &RemoveUnreachableStatement,
            "<?php\nfunction run()\n{\n    exit(1);\n    $removeMe = 10;\n}",
            "<?php\nfunction run()\n{\n    exit(1);\n}",
        );
    }

    #[test]
    fn drops_statements_after_a_break_inside_a_loop() {
        assert_rule(
            &RemoveUnreachableStatement,
            "<?php\nforeach ($items as $item) {\n    break;\n    echo $item;\n}",
            "<?php\nforeach ($items as $item) {\n    break;\n}",
        );
    }

    #[test]
    fn drops_statements_after_a_continue_inside_a_loop() {
        assert_rule(
            &RemoveUnreachableStatement,
            "<?php\nforeach ($items as $item) {\n    continue;\n    echo $item;\n}",
            "<?php\nforeach ($items as $item) {\n    continue;\n}",
        );
    }

    #[test]
    fn drops_statements_after_an_if_else_that_returns_from_every_branch() {
        assert_rule(
            &RemoveUnreachableStatement,
            "<?php\nfunction run($value)\n{\n    if ($value) {\n        return 1;\n    } elseif ($value === 2) {\n        throw new Exception();\n    } else {\n        return 2;\n    }\n    return 3;\n}",
            "<?php\nfunction run($value)\n{\n    if ($value) {\n        return 1;\n    } elseif ($value === 2) {\n        throw new Exception();\n    } else {\n        return 2;\n    }\n}",
        );
    }

    #[test]
    fn drops_statements_after_a_try_whose_body_and_catches_return() {
        assert_rule(
            &RemoveUnreachableStatement,
            "<?php\nfunction run()\n{\n    try {\n        return 1;\n    } catch (Exception $exception) {\n        return 2;\n    }\n    return 3;\n}",
            "<?php\nfunction run()\n{\n    try {\n        return 1;\n    } catch (Exception $exception) {\n        return 2;\n    }\n}",
        );
    }

    #[test]
    fn drops_statements_after_a_switch_with_a_default_returning_from_every_case() {
        assert_rule(
            &RemoveUnreachableStatement,
            "<?php\nfunction run($value)\n{\n    switch ($value) {\n        case 1:\n        case 2:\n            return 'a';\n        default:\n            return 'b';\n    }\n    return 'c';\n}",
            "<?php\nfunction run($value)\n{\n    switch ($value) {\n        case 1:\n        case 2:\n            return 'a';\n        default:\n            return 'b';\n    }\n}",
        );
    }

    #[test]
    fn drops_statements_after_an_infinite_loop_with_no_break() {
        assert_rule(
            &RemoveUnreachableStatement,
            "<?php\nfunction run()\n{\n    while (true) {\n        sleep(1);\n    }\n    return 1;\n}",
            "<?php\nfunction run()\n{\n    while (true) {\n        sleep(1);\n    }\n}",
        );
    }

    #[test]
    fn drops_statements_inside_a_class_method() {
        assert_rule(
            &RemoveUnreachableStatement,
            "<?php\nclass SomeClass\n{\n    public function run()\n    {\n        return 5;\n        $removeMe = 10;\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function run()\n    {\n        return 5;\n    }\n}",
        );
    }

    #[test]
    fn keeps_statements_after_an_if_without_else() {
        let source = "<?php\nfunction run($value)\n{\n    if ($value) {\n        return 1;\n    }\n    return 2;\n}";
        assert_rule(&RemoveUnreachableStatement, source, source);
    }

    #[test]
    fn keeps_statements_after_an_if_else_whose_branch_only_breaks() {
        let source = "<?php\nforeach ($items as $item) {\n    if ($item) {\n        break;\n    } else {\n        return;\n    }\n    echo $item;\n}";
        assert_rule(&RemoveUnreachableStatement, source, source);
    }

    #[test]
    fn keeps_statements_after_a_switch_without_default() {
        let source = "<?php\nfunction run($value)\n{\n    switch ($value) {\n        case 1:\n            return 'a';\n    }\n    return 'c';\n}";
        assert_rule(&RemoveUnreachableStatement, source, source);
    }

    #[test]
    fn keeps_statements_after_a_switch_holding_a_break() {
        let source = "<?php\nfunction run($value)\n{\n    switch ($value) {\n        case 1:\n            if ($value) {\n                break;\n            }\n            return 'a';\n        default:\n            return 'b';\n    }\n    return 'c';\n}";
        assert_rule(&RemoveUnreachableStatement, source, source);
    }

    #[test]
    fn keeps_statements_after_an_infinite_loop_with_a_break() {
        let source = "<?php\nfunction run()\n{\n    while (true) {\n        if (rand()) {\n            break;\n        }\n    }\n    return 1;\n}";
        assert_rule(&RemoveUnreachableStatement, source, source);
    }

    #[test]
    fn drops_statements_after_an_infinite_loop_whose_break_sits_in_a_closure() {
        assert_rule(
            &RemoveUnreachableStatement,
            "<?php\nfunction run()\n{\n    for (;;) {\n        $callback = function () {\n            foreach ([] as $item) {\n                break;\n            }\n        };\n    }\n    return 1;\n}",
            "<?php\nfunction run()\n{\n    for (;;) {\n        $callback = function () {\n            foreach ([] as $item) {\n                break;\n            }\n        };\n    }\n}",
        );
    }

    #[test]
    fn keeps_statements_after_a_conditional_loop() {
        let source = "<?php\nfunction run($value)\n{\n    while ($value) {\n        $value--;\n    }\n    return 1;\n}";
        assert_rule(&RemoveUnreachableStatement, source, source);
    }

    #[test]
    fn keeps_a_tail_holding_a_goto_label() {
        let source = "<?php\nfunction run()\n{\n    goto end;\n    echo 1;\n    end:\n    return 2;\n}";
        assert_rule(&RemoveUnreachableStatement, source, source);
    }

    #[test]
    fn keeps_a_tail_carrying_a_comment() {
        let source = "<?php\nfunction run()\n{\n    return 5;\n    // keep me\n    $removeMe = 10;\n}";
        assert_rule(&RemoveUnreachableStatement, source, source);
    }

    #[test]
    fn keeps_a_hoisted_class_declaration_after_a_file_level_return() {
        let source = "<?php\nreturn;\nclass SomeClass\n{\n}";
        assert_rule(&RemoveUnreachableStatement, source, source);
    }

    #[test]
    fn keeps_inline_html_after_a_return() {
        let source = "<?php\nreturn;\n?>\n<p>html</p>";
        assert_rule(&RemoveUnreachableStatement, source, source);
    }
}
