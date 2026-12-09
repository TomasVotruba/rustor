//! Drops an `if` right above a `return` when it changes nothing: its body is
//! empty, or holds only the very same `return`. Its condition must be free of
//! side effects, and it must have no `elseif`/`else` and no comments.

use std::collections::HashSet;

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::{comment_text, remove_statements, rewrite_statements, token_text};
use rustor_base::rule::internal::sideeffect;

/// Removes a dead condition above a return.
#[derive(Default)]
pub struct RemoveDeadConditionAboveReturn;

impl RemoveDeadConditionAboveReturn {
    pub fn new() -> Self {
        RemoveDeadConditionAboveReturn
    }
}

impl Rule for RemoveDeadConditionAboveReturn {
    fn name(&self) -> &'static str {
        "remove-dead-condition-above-return"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        rewrite_statements(root, &mut |statements| {
            let mut dead = HashSet::new();
            for index in 1..statements.len() {
                if is_dead(&statements[index - 1], &statements[index]) {
                    dead.insert(index - 1);
                }
            }
            if dead.is_empty() {
                return;
            }
            changed = true;
            let mut position = 0;
            remove_statements(arena, statements, &mut |_| {
                position += 1;
                dead.contains(&(position - 1))
            });
        });
        changed
    }
}

/// Whether a bare if ends up at the following return either way.
fn is_dead(node: &Node<'_>, return_node: &Node<'_>) -> bool {
    let (Node::StmtIf(if_node), Node::StmtReturn(_)) = (node, return_node) else {
        return false;
    };
    let Some(Node::StmtStmtList(body)) = &if_node.stmt else {
        return false;
    };
    if if_node.colon_tkn.is_some()
        || if_node.else_if.as_ref().is_some_and(|else_ifs| !else_ifs.is_empty())
        || if_node.r#else.is_some()
    {
        return false;
    }
    if !sideeffect::pure(if_node.cond.as_ref()) || !comment_text(node).is_empty() {
        return false;
    }
    match body.stmts.as_deref().unwrap_or_default() {
        [] => true,
        [inner @ Node::StmtReturn(_)] => token_text(inner) == token_text(return_node),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveDeadConditionAboveReturn::new(), source, expected);
    }

    #[test]
    fn drops_an_if_returning_the_same_value_as_the_next_return() {
        check(
            r"<?php
function run($value)
{
    $value++;

    if ($value === 1) {
        return 'yes';
    }

    return 'yes';
}",
            r"<?php
function run($value)
{
    $value++;

    return 'yes';
}",
        );
    }

    #[test]
    fn drops_an_empty_if_above_a_return() {
        check(
            r"<?php
function run()
{
    if (1 === 1) {

    }

    return 'yes';
}",
            r"<?php
function run()
{
    return 'yes';
}",
        );
    }

    #[test]
    fn keeps_an_if_returning_something_else_or_doing_more() {
        let source = r"<?php
function run()
{
    if (1 === 1) {
        return 'no';
    }
    if (1 === 1) {
        echo 'statement';
        return 'yes';
    }
    return 'yes';
}";
        check(source, source);
    }

    #[test]
    fn keeps_an_if_with_a_side_effect_a_branch_or_a_comment() {
        let source = r"<?php
function run($entity)
{
    if ($entity->save()) {
        return true;
    }
    return true;
}
function other($value)
{
    if ($value) {
        return 1;
    } else {
        return 2;
    }
    return 1;
}
function commented($value)
{
    if ($value) {
        // note
        return 1;
    }
    return 1;
}";
        check(source, source);
    }
}
