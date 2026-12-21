//! Drops the extra `default` clauses of a switch, which PHP 7.0 made a compile
//! error. PHP 5 jumped to the last one, so an earlier default only ran when a
//! case above fell through into it; a default no case falls into is dead and
//! goes. A switch with a default reached by fallthrough is left alone.

use php_parser::ast::{Arena, Node, StmtSwitch};
use php_parser::version::Version;
use php_parser::visitor::walk_mut::walk_mut;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::{comment_text, inspect, remove_statements};

/// Removes the dead earlier defaults of a switch.
#[derive(Default)]
pub struct ReduceMultipleDefaultSwitch {
    php_version: Option<Version>,
}

impl ReduceMultipleDefaultSwitch {
    pub fn new(php_version: Option<Version>) -> Self {
        ReduceMultipleDefaultSwitch { php_version }
    }
}

impl Rule for ReduceMultipleDefaultSwitch {
    fn name(&self) -> &'static str {
        "reduce-multiple-default-switch"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["switch"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        let mut changed = false;
        walk_mut(root, &mut |node| {
            if let Node::StmtSwitch(switch) = node {
                changed |= reduce(context.arena, switch);
            }
        });
        changed
    }
}

/// Whether it removed a default.
fn reduce<'a>(arena: &'a Arena, switch: &mut StmtSwitch<'a>) -> bool {
    let Some(cases) = switch.cases.as_mut() else {
        return false;
    };
    let is_default = |case: &Node<'_>| matches!(case, Node::StmtDefault(_));
    if cases.iter().filter(|case| is_default(case)).count() < 2 {
        return false;
    }
    let Some(last_default) = cases.iter().rposition(is_default) else {
        return false;
    };

    let mut dead = vec![false; cases.len()];
    let mut falls_through = false;
    for (index, case) in cases.iter().enumerate() {
        let default = is_default(case);
        let live = !default || index == last_default || falls_through;
        if default && index != last_default {
            if live || !comment_text(case).is_empty() || has_label(case) {
                return false;
            }
            dead[index] = true;
        }
        falls_through = live && !terminates(statements_of(case));
    }

    let mut index = 0;
    remove_statements(arena, cases, &mut |_| {
        index += 1;
        dead[index - 1]
    });
    dead.contains(&true)
}

fn statements_of<'t, 'a>(case: &'t Node<'a>) -> &'t [Node<'a>] {
    match case {
        Node::StmtCase(clause) => clause.stmts.as_deref().unwrap_or_default(),
        Node::StmtDefault(clause) => clause.stmts.as_deref().unwrap_or_default(),
        _ => &[],
    }
}

/// Whether a clause ends in a statement control never passes, so the clause
/// below it is not reached by falling through.
fn terminates(statements: &[Node<'_>]) -> bool {
    match statements.last() {
        Some(
            Node::StmtBreak(_) | Node::StmtContinue(_) | Node::StmtReturn(_) | Node::StmtThrow(_) | Node::StmtGoto(_),
        ) => true,
        Some(Node::StmtExpression(statement)) => {
            matches!(statement.expr, Some(Node::ExprExit(_) | Node::ExprThrow(_)))
        }
        Some(Node::StmtStmtList(list)) => terminates(list.stmts.as_deref().unwrap_or_default()),
        _ => false,
    }
}

/// Whether a clause holds a goto label, which a jump could reach.
fn has_label(node: &Node<'_>) -> bool {
    let mut found = false;
    inspect(node, &mut |child| {
        found |= matches!(child, Node::StmtLabel(_));
        !found
    });
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn drops_a_default_after_a_break() {
        assert_rule(
            &ReduceMultipleDefaultSwitch::default(),
            "<?php switch ($a) {\n    case 5:\n        echo 5;\n        break;\n    default:\n        echo \"Hello\";\n\n    default:\n        echo \"Bye\";\n        break;\n}",
            "<?php switch ($a) {\n    case 5:\n        echo 5;\n        break;\n\n    default:\n        echo \"Bye\";\n        break;\n}",
        );
    }

    #[test]
    fn drops_a_chain_of_dead_defaults() {
        assert_rule(
            &ReduceMultipleDefaultSwitch::default(),
            "<?php switch ($a) {\n    case 5:\n        break;\n    default:\n        echo 1;\n    default:\n        echo 2;\n        break;\n    default:\n        echo 3;\n}",
            "<?php switch ($a) {\n    case 5:\n        break;\n    default:\n        echo 3;\n}",
        );
    }

    #[test]
    fn drops_a_default_hidden_between_cases() {
        assert_rule(
            &ReduceMultipleDefaultSwitch::default(),
            "<?php switch ($a) {\n    case 1:\n        return 1;\n    default: $b = 2;\n        break;\n    case 3:\n        $b = 3;\n        break;\n    default: $b = false;\n}",
            "<?php switch ($a) {\n    case 1:\n        return 1;\n    case 3:\n        $b = 3;\n        break;\n    default: $b = false;\n}",
        );
    }

    #[test]
    fn leaves_a_default_reached_by_fallthrough_untouched() {
        let source = "<?php switch ($a) {\n    case 5:\n        echo 5;\n    default:\n        echo 1;\n        break;\n    default:\n        echo 2;\n}";
        assert_rule(&ReduceMultipleDefaultSwitch::default(), source, source);
    }

    #[test]
    fn leaves_a_dead_default_with_a_comment_untouched() {
        let source = "<?php switch ($a) {\n    case 5:\n        break;\n    default:\n        // old\n        echo 1;\n    default:\n        echo 2;\n}";
        assert_rule(&ReduceMultipleDefaultSwitch::default(), source, source);
    }

    #[test]
    fn leaves_a_single_default_untouched() {
        let source = "<?php switch ($a) {\n    case 5:\n        break;\n    default:\n        echo 2;\n}";
        assert_rule(&ReduceMultipleDefaultSwitch::default(), source, source);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php switch ($a) {\n    case 5:\n        break;\n    default:\n        echo 1;\n    default:\n        echo 2;\n}";
        assert_rule(
            &ReduceMultipleDefaultSwitch::new(Some(Version::new(5, 6))),
            source,
            source,
        );
    }
}
