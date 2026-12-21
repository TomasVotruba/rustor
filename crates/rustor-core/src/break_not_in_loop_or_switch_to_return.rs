//! Fixes a `break` that sits in no loop or switch, which PHP 7.0 rejects at
//! compile time. Inside an `if` it becomes the `return` the code meant;
//! anywhere else it is dropped.

use std::collections::HashSet;

use php_parser::ast::{IntoNode, Node, StmtBreak, StmtReturn};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::{
    comment_text, inspect, remove_statements, replace, rewrite_statements, token_comments,
};
use rustor_base::rule::internal::tokens;

/// Turns a misplaced `break` into `return`, or drops it.
#[derive(Default)]
pub struct BreakNotInLoopOrSwitchToReturn {
    php_version: Option<Version>,
}

impl BreakNotInLoopOrSwitchToReturn {
    pub fn new(php_version: Option<Version>) -> Self {
        BreakNotInLoopOrSwitchToReturn { php_version }
    }
}

impl Rule for BreakNotInLoopOrSwitchToReturn {
    fn name(&self) -> &'static str {
        "break-not-in-loop-or-switch-to-return"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["break"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        let arena = context.arena;

        let mut in_loop = HashSet::new();
        let mut in_if = HashSet::new();
        inspect(root, &mut |node| {
            match node {
                Node::StmtFor(_)
                | Node::StmtForeach(_)
                | Node::StmtWhile(_)
                | Node::StmtDo(_)
                | Node::StmtSwitch(_) => mark_breaks(node, &mut in_loop),
                Node::StmtIf(_) => mark_breaks(node, &mut in_if),
                _ => {}
            }
            true
        });

        let misplaced = |node: &Node<'_>| -> bool {
            let Node::StmtBreak(break_statement) = node else {
                return false;
            };
            !in_loop.contains(&address(break_statement))
                && break_statement.break_tkn.is_some()
                && comment_text(node) == token_comments(break_statement.break_tkn)
        };

        let mut changed = false;
        replace(root, &mut |node| {
            if !misplaced(node) {
                return None;
            }
            let Node::StmtBreak(break_statement) = node else {
                return None;
            };
            if !in_if.contains(&address(break_statement)) {
                return None;
            }
            let break_token = break_statement.break_tkn?;
            changed = true;
            let return_token = tokens::with_trivia(
                arena,
                tokens::token(arena, TokenId::T_RETURN, "return"),
                break_token.free_floating,
            );
            Some(
                StmtReturn {
                    return_tkn: Some(return_token),
                    semi_colon_tkn: break_statement.semi_colon_tkn,
                    ..Default::default()
                }
                .node(arena),
            )
        });

        rewrite_statements(root, &mut |statements| {
            remove_statements(arena, statements, &mut |statement| {
                let remove = misplaced(statement)
                    && matches!(statement, Node::StmtBreak(break_statement) if token_comments(break_statement.break_tkn).is_empty());
                changed |= remove;
                remove
            });
        });
        changed
    }
}

fn address(break_statement: &StmtBreak<'_>) -> usize {
    break_statement as *const StmtBreak<'_> as usize
}

/// Marks every `break` below node, stopping at function and class bodies,
/// where a `break` belongs to another context.
fn mark_breaks(node: &Node<'_>, marked: &mut HashSet<usize>) {
    inspect(node, &mut |child| match child {
        Node::StmtFunction(_)
        | Node::StmtClass(_)
        | Node::StmtTrait(_)
        | Node::StmtEnum(_)
        | Node::StmtInterface(_)
        | Node::ExprClosure(_)
        | Node::ExprArrowFunction(_) => false,
        Node::StmtBreak(break_statement) => {
            marked.insert(address(break_statement));
            true
        }
        _ => true,
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn turns_a_break_in_an_if_into_return() {
        assert_rule(
            &BreakNotInLoopOrSwitchToReturn::default(),
            "<?php function run($a) {\n    if ($a) {\n        break;\n    }\n    echo 1;\n}",
            "<?php function run($a) {\n    if ($a) {\n        return;\n    }\n    echo 1;\n}",
        );
    }

    #[test]
    fn turns_a_break_in_an_else_into_return() {
        assert_rule(
            &BreakNotInLoopOrSwitchToReturn::default(),
            "<?php function run($a) {\n    if ($a) {\n        echo 1;\n    } else {\n        break 1;\n    }\n}",
            "<?php function run($a) {\n    if ($a) {\n        echo 1;\n    } else {\n        return;\n    }\n}",
        );
    }

    #[test]
    fn drops_a_break_outside_any_if() {
        assert_rule(
            &BreakNotInLoopOrSwitchToReturn::default(),
            "<?php function run($a) {\n    echo 1;\n    break;\n}",
            "<?php function run($a) {\n    echo 1;\n}",
        );
    }

    #[test]
    fn leaves_a_break_in_a_loop_untouched() {
        let source = "<?php function run($values) {\n    foreach ($values as $value) {\n        if ($value) {\n            break;\n        }\n    }\n}";
        assert_rule(&BreakNotInLoopOrSwitchToReturn::default(), source, source);
    }

    #[test]
    fn leaves_a_break_in_a_switch_untouched() {
        let source = "<?php switch ($a) {\n    case 1:\n        break;\n}";
        assert_rule(&BreakNotInLoopOrSwitchToReturn::default(), source, source);
    }

    #[test]
    fn fixes_a_break_in_a_closure_defined_inside_a_loop() {
        assert_rule(
            &BreakNotInLoopOrSwitchToReturn::default(),
            "<?php foreach ($values as $value) {\n    $f = function () use ($value) {\n        if ($value) {\n            break;\n        }\n    };\n}",
            "<?php foreach ($values as $value) {\n    $f = function () use ($value) {\n        if ($value) {\n            return;\n        }\n    };\n}",
        );
    }

    #[test]
    fn leaves_a_break_with_a_comment_untouched() {
        let source = "<?php function run($a) {\n    echo 1;\n    // stop\n    break;\n}";
        assert_rule(&BreakNotInLoopOrSwitchToReturn::default(), source, source);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php function run($a) {\n    if ($a) {\n        break;\n    }\n}";
        assert_rule(
            &BreakNotInLoopOrSwitchToReturn::new(Some(Version::new(5, 6))),
            source,
            source,
        );
    }
}
