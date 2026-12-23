//! Joins an `else if` into the single `elseif` keyword PSR-12 prescribes.
//! `else { if (...) }`, whose inner if sits in a brace block, is left alone.

use php_parser::ast::{IntoNode, Node, StmtElseIf, Vec};
use php_parser::token::TokenId;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::tokens;

/// Rewrites every `else if` into `elseif`.
pub struct ElseIfToElseif;

impl Rule for ElseIfToElseif {
    fn name(&self) -> &'static str {
        "else-if-to-elseif"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtIf(statement) = node else {
                return true;
            };
            // a run of `else if ... else if ...` flattens in one visit
            while let Some(Node::StmtElse(else_clause)) = &mut statement.r#else {
                let Some(Node::StmtIf(inner)) = &mut else_clause.stmt else {
                    break;
                };
                let keyword = tokens::token(arena, TokenId::T_ELSEIF, "elseif");
                let leading = else_clause.else_tkn.and_then(|token| token.free_floating);
                let else_if = StmtElseIf {
                    else_if_tkn: Some(tokens::with_trivia(arena, keyword, leading)),
                    open_parenthesis_tkn: inner.open_parenthesis_tkn,
                    cond: inner.cond.take(),
                    close_parenthesis_tkn: inner.close_parenthesis_tkn,
                    colon_tkn: inner.colon_tkn,
                    stmt: inner.stmt.take(),
                    ..Default::default()
                }
                .node(arena);
                let inner_else_ifs = inner.else_if.take();
                let inner_else = inner.r#else.take();
                let chain = statement.else_if.get_or_insert_with(|| Vec::new_in(arena));
                chain.push(else_if);
                chain.extend(inner_else_ifs.into_iter().flatten());
                statement.r#else = inner_else;
                changed = true;
            }
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn joins_else_if_into_elseif() {
        assert_rule(
            &ElseIfToElseif,
            "<?php if ($a) {\n} else if ($b) {\n}",
            "<?php if ($a) {\n} elseif ($b) {\n}",
        );
    }

    #[test]
    fn joins_a_run_of_else_if_in_one_pass() {
        assert_rule(
            &ElseIfToElseif,
            "<?php if ($a) {\n} else if ($b) {\n} else if ($c) {\n}",
            "<?php if ($a) {\n} elseif ($b) {\n} elseif ($c) {\n}",
        );
    }

    #[test]
    fn keeps_the_trailing_else_after_joining() {
        assert_rule(
            &ElseIfToElseif,
            "<?php if ($a) {\n} else if ($b) {\n} else {\n}",
            "<?php if ($a) {\n} elseif ($b) {\n} else {\n}",
        );
    }

    #[test]
    fn keeps_an_existing_elseif_before_the_joined_one() {
        assert_rule(
            &ElseIfToElseif,
            "<?php if ($a) {\n} elseif ($b) {\n} else if ($c) {\n}",
            "<?php if ($a) {\n} elseif ($b) {\n} elseif ($c) {\n}",
        );
    }

    #[test]
    fn leaves_a_plain_else_untouched() {
        assert_rule(
            &ElseIfToElseif,
            "<?php if ($a) {\n} else {\n}",
            "<?php if ($a) {\n} else {\n}",
        );
    }

    #[test]
    fn leaves_else_with_a_braced_if_untouched() {
        assert_rule(
            &ElseIfToElseif,
            "<?php if ($a) {\n} else {\n    if ($b) {\n    }\n}",
            "<?php if ($a) {\n} else {\n    if ($b) {\n    }\n}",
        );
    }
}
