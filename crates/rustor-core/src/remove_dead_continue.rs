//! Drops a `continue` that is the last statement of a loop body, where the
//! loop would move to its next iteration anyway. Only a bare `continue` or
//! one with the literal level 1 goes.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{comment_text, inspect_mut};

/// Removes a trailing continue from a loop body.
pub struct RemoveDeadContinue;

impl Rule for RemoveDeadContinue {
    fn name(&self) -> &'static str {
        "remove-dead-continue"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["continue"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, _context: &FileContext<'a>) -> bool {
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let body = match node {
                Node::StmtWhile(node) => &mut node.stmt,
                Node::StmtDo(node) => &mut node.stmt,
                Node::StmtFor(node) => &mut node.stmt,
                Node::StmtForeach(node) => &mut node.stmt,
                _ => return true,
            };
            changed |= trim_body(body.as_mut());
            true
        });
        changed
    }
}

/// Pops every trailing dead continue off a braced loop body. An unbraced
/// single-statement body is left alone. Returns whether any was popped.
fn trim_body(body: Option<&mut Node<'_>>) -> bool {
    let Some(Node::StmtStmtList(list)) = body else {
        return false;
    };
    let Some(statements) = &mut list.stmts else {
        return false;
    };
    let mut changed = false;
    while statements.last().is_some_and(is_dead_continue) {
        statements.pop();
        changed = true;
    }
    changed
}

/// Whether a statement is a `continue` targeting the innermost loop, carrying
/// no comment that would be lost with it.
fn is_dead_continue(statement: &Node<'_>) -> bool {
    let Node::StmtContinue(continue_statement) = statement else {
        return false;
    };
    if !comment_text(statement).is_empty() {
        return false;
    }
    match &continue_statement.expr {
        None => true,
        Some(Node::ScalarLnumber(number)) => parse_int(text(number.value)).is_some_and(|level| level < 2),
        Some(_) => false,
    }
}

/// Parses an integer literal the way Go's `strconv.ParseInt(s, 0, 64)` does:
/// a `0x`, `0b`, `0o` or `0` prefix picks the base, underscores are allowed.
fn parse_int(literal: &str) -> Option<i64> {
    let digits = literal.replace('_', "");
    let lower = digits.to_ascii_lowercase();
    let (radix, rest) = if let Some(rest) = lower.strip_prefix("0x") {
        (16, rest)
    } else if let Some(rest) = lower.strip_prefix("0b") {
        (2, rest)
    } else if let Some(rest) = lower.strip_prefix("0o") {
        (8, rest)
    } else if lower.len() > 1 && lower.starts_with('0') {
        (8, &lower[1..])
    } else {
        (10, lower.as_str())
    };
    if rest.is_empty() || !rest.chars().all(|character| character.is_digit(radix)) {
        return None;
    }
    i64::from_str_radix(rest, radix).ok()
}

#[cfg(test)]
mod tests {
    use super::RemoveDeadContinue;
    use rustor_base::testing::assert_rule;

    #[test]
    fn applies() {
        let cases = [
            // drops a trailing continue from a while loop
            (
                "<?php\nwhile ($i < 10) {\n    ++$i;\n    continue;\n}",
                "<?php\nwhile ($i < 10) {\n    ++$i;\n}",
            ),
            // drops a trailing continue from a foreach loop
            (
                "<?php\nforeach ($items as $item) {\n    echo $item;\n    continue;\n}",
                "<?php\nforeach ($items as $item) {\n    echo $item;\n}",
            ),
            // drops a trailing continue from a for loop
            (
                "<?php\nfor ($i = 0; $i < 10; ++$i) {\n    echo $i;\n    continue;\n}",
                "<?php\nfor ($i = 0; $i < 10; ++$i) {\n    echo $i;\n}",
            ),
            // drops a trailing continue from a do-while loop
            (
                "<?php\ndo {\n    ++$i;\n    continue;\n} while ($i < 10);",
                "<?php\ndo {\n    ++$i;\n} while ($i < 10);",
            ),
            // drops a trailing continue 1
            (
                "<?php\nwhile ($i < 10) {\n    ++$i;\n    continue 1;\n}",
                "<?php\nwhile ($i < 10) {\n    ++$i;\n}",
            ),
            // drops several trailing continues
            (
                "<?php\nwhile ($i < 10) {\n    ++$i;\n    continue;\n    continue;\n}",
                "<?php\nwhile ($i < 10) {\n    ++$i;\n}",
            ),
            // drops a body-only continue
            (
                "<?php\nwhile ($i++ < 10) {\n    continue;\n}",
                "<?php\nwhile ($i++ < 10) {\n}",
            ),
            // keeps a continue 2
            (
                "<?php\nforeach ($items as $item) {\n    while ($i < 10) {\n        ++$i;\n        continue 2;\n    }\n}",
                "<?php\nforeach ($items as $item) {\n    while ($i < 10) {\n        ++$i;\n        continue 2;\n    }\n}",
            ),
            // keeps a continue that is not last
            (
                "<?php\nforeach ($items as $item) {\n    if ($item) {\n        continue;\n    }\n    echo $item;\n}",
                "<?php\nforeach ($items as $item) {\n    if ($item) {\n        continue;\n    }\n    echo $item;\n}",
            ),
            // keeps a continue in a nested if
            (
                "<?php\nforeach ($items as $item) {\n    if ($item) {\n        echo $item;\n        continue;\n    }\n}",
                "<?php\nforeach ($items as $item) {\n    if ($item) {\n        echo $item;\n        continue;\n    }\n}",
            ),
            // keeps an unbraced continue body
            (
                "<?php\nwhile ($i++ < 10) continue;",
                "<?php\nwhile ($i++ < 10) continue;",
            ),
            // keeps a continue carrying a comment
            (
                "<?php\nwhile ($i < 10) {\n    ++$i;\n    // next one\n    continue;\n}",
                "<?php\nwhile ($i < 10) {\n    ++$i;\n    // next one\n    continue;\n}",
            ),
        ];
        for (source, expected) in cases {
            assert_rule(&RemoveDeadContinue, source, expected);
        }
    }
}
