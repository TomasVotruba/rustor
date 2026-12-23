//! Turns a `continue` that targets a switch into the `break` it already acts
//! as. PHP treats a switch as a loop for `continue`, so the bare form, or
//! `continue 1`, leaves the switch; PHP 7.3 warns about it.

use php_parser::ast::{Arena, IntoNode, Node, StmtBreak};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::{self, comment_text};
use rustor_base::rule::internal::tokens;

/// Replaces a switch-level `continue` with `break`.
#[derive(Default)]
pub struct ContinueToBreakInSwitch {
    pub php_version: Option<Version>,
}

impl ContinueToBreakInSwitch {
    pub fn new(php_version: Option<Version>) -> Self {
        ContinueToBreakInSwitch { php_version }
    }
}

impl Rule for ContinueToBreakInSwitch {
    fn name(&self) -> &'static str {
        "continue-to-break-in-switch"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["continue"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .as_ref()
            .is_some_and(|version| version.less(&Version::new(5, 2)))
        {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            if let Node::StmtSwitch(switch) = node {
                for case in switch.cases.iter_mut().flatten() {
                    changed |= replace_in_switch_body(arena, case);
                }
            }
            true
        });
        changed
    }
}

/// Replaces every `continue` statement aimed at the switch below node. Loops
/// and function bodies are not entered: their own `continue` targets something
/// else.
fn replace_in_switch_body<'a>(arena: &'a Arena, node: &mut Node<'a>) -> bool {
    let mut changed = false;
    nodewalk::inspect_mut(node, &mut |child| {
        match child {
            Node::StmtFor(_)
            | Node::StmtForeach(_)
            | Node::StmtWhile(_)
            | Node::StmtDo(_)
            | Node::StmtFunction(_)
            | Node::StmtClass(_)
            | Node::StmtTrait(_)
            | Node::StmtEnum(_)
            | Node::StmtInterface(_)
            | Node::ExprClosure(_)
            | Node::ExprArrowFunction(_) => return false,
            Node::StmtCase(holder) => changed |= replace_all(arena, holder.stmts.as_deref_mut()),
            Node::StmtDefault(holder) => changed |= replace_all(arena, holder.stmts.as_deref_mut()),
            Node::StmtStmtList(holder) => changed |= replace_all(arena, holder.stmts.as_deref_mut()),
            Node::StmtTry(holder) => changed |= replace_all(arena, holder.stmts.as_deref_mut()),
            Node::StmtCatch(holder) => changed |= replace_all(arena, holder.stmts.as_deref_mut()),
            Node::StmtFinally(holder) => changed |= replace_all(arena, holder.stmts.as_deref_mut()),
            Node::StmtIf(holder) => changed |= replace(arena, holder.stmt.as_mut()),
            Node::StmtElseIf(holder) => changed |= replace(arena, holder.stmt.as_mut()),
            Node::StmtElse(holder) => changed |= replace(arena, holder.stmt.as_mut()),
            _ => {}
        }
        true
    });
    changed
}

fn replace_all<'a>(arena: &'a Arena, statements: Option<&mut [Node<'a>]>) -> bool {
    let mut changed = false;
    for statement in statements.unwrap_or_default() {
        changed |= replace(arena, Some(statement));
    }
    changed
}

/// Swaps a switch-level `continue` for a `break`.
fn replace<'a>(arena: &'a Arena, statement: Option<&mut Node<'a>>) -> bool {
    let Some(statement) = statement else {
        return false;
    };
    let Node::StmtContinue(continue_statement) = statement else {
        return false;
    };
    let Some(continue_token) = continue_statement.continue_tkn else {
        return false;
    };
    if !targets_switch(continue_statement.expr.as_ref()) {
        return false;
    }
    let break_token = tokens::with_trivia(
        arena,
        tokens::token(arena, TokenId::T_BREAK, "break"),
        continue_token.free_floating,
    );
    *statement = StmtBreak {
        break_tkn: Some(break_token),
        semi_colon_tkn: continue_statement.semi_colon_tkn,
        ..Default::default()
    }
    .node(arena);
    true
}

/// Whether a `continue` level leaves the innermost switch: none, or a
/// literal `1`. A computed level is unknown without types, and a comment on
/// the level would be lost.
fn targets_switch(level: Option<&Node<'_>>) -> bool {
    let Some(mut level) = level else {
        return true;
    };
    if let Node::ExprBrackets(brackets) = level
        && comment_text(level).is_empty()
        && let Some(inner) = &brackets.expr
    {
        level = inner;
    }
    matches!(level, Node::ScalarLnumber(number) if number.value == Some(b"1".as_slice()))
        && comment_text(level).is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&ContinueToBreakInSwitch::default(), source, expected);
    }

    #[test]
    fn replaces_a_bare_continue_in_a_case() {
        check(
            "<?php switch ($a) { case 1: echo 1; continue; case 2: break; }",
            "<?php switch ($a) { case 1: echo 1; break; case 2: break; }",
        );
    }

    #[test]
    fn replaces_continue_1() {
        check(
            "<?php switch ($a) { default: continue 1; }",
            "<?php switch ($a) { default: break; }",
        );
    }

    #[test]
    fn replaces_a_continue_nested_in_an_if() {
        check(
            "<?php foreach ($items as $item) { switch ($a) { case 1: if ($b) { continue; } else continue; } }",
            "<?php foreach ($items as $item) { switch ($a) { case 1: if ($b) { break; } else break; } }",
        );
    }

    #[test]
    fn leaves_continue_2_untouched_it_targets_the_loop() {
        let source = "<?php foreach ($items as $item) { switch ($a) { case 1: continue 2; } }";
        check(source, source);
    }

    #[test]
    fn leaves_a_computed_level_untouched() {
        let source = "<?php foreach ($items as $item) { switch ($a) { case 1: continue $x; } }";
        check(source, source);
    }

    #[test]
    fn leaves_a_continue_of_a_loop_inside_the_case_untouched() {
        let source = "<?php switch ($a) { case 1: foreach ($items as $item) { continue; } break; }";
        check(source, source);
    }

    #[test]
    fn leaves_a_continue_inside_a_closure_untouched() {
        let source = "<?php switch ($a) { case 1: $f = function () { while (1) { continue; } }; break; }";
        check(source, source);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php switch ($a) { case 1: continue; }";
        assert_rule(&ContinueToBreakInSwitch::new(Some(Version::new(5, 1))), source, source);
    }
}
