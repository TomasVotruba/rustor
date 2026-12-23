//! Merges switch cases whose bodies are identical into one body shared by all
//! their labels, the way Rector's RemoveDuplicatedCaseInSwitchRector does.
//! A later case moves up behind the first one, or the group moves down to the
//! default so it stays last. Cases with a call or other dynamic label never
//! move over another case, a case reached by fall-through never moves, and a
//! switch with a repeated label is left alone.

use std::collections::BTreeMap;

use php_parser::ast::{Arena, Node, Vec};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::{self, comment_text, token_text};
use rustor_base::rule::internal::tokens;

/// Merges switch cases with identical bodies.
pub struct RemoveDuplicatedCaseInSwitch;

impl Rule for RemoveDuplicatedCaseInSwitch {
    fn name(&self) -> &'static str {
        "remove-duplicated-case-in-switch"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["switch"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            if let Node::StmtSwitch(switch) = node
                && let Some(cases) = switch.cases.as_mut()
            {
                changed |= merge_duplicated_cases(context.arena, cases);
            }
            true
        });
        changed
    }
}

/// Merges each later case whose body repeats an earlier one with it, the
/// empty labels right above each case moving along. The merged cases sit
/// where the first of them was, or where the default was. Whether any case
/// was merged.
fn merge_duplicated_cases<'a>(arena: &'a Arena, cases: &mut Vec<'a, Node<'a>>) -> bool {
    if cases.len() < 2 || cases.iter().any(|case| case_body(case).is_none()) || has_duplicated_labels(cases) {
        return false;
    }
    let fallen_into = fallen_into_cases(cases);
    let is_default_last = cases.last().is_some_and(is_default);
    let mut processed = vec![false; cases.len()];
    let mut placed: BTreeMap<usize, std::vec::Vec<usize>> = BTreeMap::new();
    let mut empty_above = std::vec::Vec::new();
    let mut changed = false;
    for outer in 0..cases.len() {
        if processed[outer] {
            continue;
        }
        processed[outer] = true;
        if is_empty(&cases[outer]) {
            placed.insert(outer, vec![outer]);
            empty_above.push(outer);
            continue;
        }
        let outer_empty = std::mem::take(&mut empty_above);
        let mut without_body = std::vec::Vec::new();
        let mut equal = std::vec::Vec::new();
        let mut has_cases_between = false;
        let mut are_cases_between_static = true;
        let mut anchor = outer;
        let mut is_outer_static = outer_empty
            .iter()
            .chain([&outer])
            .all(|&index| is_static(&cases[index]));
        let is_outer_fallen_into = fallen_into[outer];
        for inner in 0..cases.len() {
            if processed[inner] {
                continue;
            }
            if is_empty(&cases[inner]) {
                without_body.push(inner);
                continue;
            }
            let group: std::vec::Vec<usize> = without_body.drain(..).chain([inner]).collect();
            let is_inner_static = group.iter().all(|&index| is_static(&cases[index]));
            if fallen_into[inner] {
                has_cases_between = true;
                are_cases_between_static &= is_inner_static;
                continue;
            }
            let mut can_move = !has_cases_between || (are_cases_between_static && is_outer_static && is_inner_static);
            if has_cases_between
                && (is_outer_fallen_into || !is_default_last)
                && group.iter().any(|&index| is_default(&cases[index]))
            {
                can_move = false;
            }
            let bodies = (case_body(&cases[outer]), case_body(&cases[inner]));
            if can_move
                && let (Some(body), Some(inner_body)) = bodies
                && same_body(body, inner_body)
            {
                for &index in &group {
                    processed[index] = true;
                    if is_default(&cases[index]) {
                        anchor = index;
                    }
                }
                equal.extend(group);
                is_outer_static &= is_inner_static;
            } else {
                has_cases_between = true;
                are_cases_between_static &= is_inner_static;
            }
        }
        if equal.is_empty() {
            placed.insert(outer, vec![outer]);
            continue;
        }
        changed = true;
        let body = take_body(&mut cases[outer]);
        for &index in &equal {
            take_body(&mut cases[index]);
        }
        if let Some(&last) = equal.last() {
            set_body(&mut cases[last], body);
        }
        for &index in outer_empty.iter().chain([&outer]).chain(&equal) {
            use_colon_separator(arena, &mut cases[index]);
        }
        let mut merged = if anchor == outer {
            vec![outer]
        } else {
            for index in &outer_empty {
                placed.remove(index);
            }
            outer_empty.iter().copied().chain([outer]).collect()
        };
        merged.extend(equal);
        placed.insert(anchor, merged);
    }
    if !changed {
        return false;
    }
    let mut taken: std::vec::Vec<Option<Node<'a>>> = cases.drain(..).map(Some).collect();
    for index in placed.into_values().flatten() {
        if let Some(case) = taken[index].take() {
            cases.push(case);
        }
    }
    true
}

/// Whether two case labels are written the same way; the later one is never
/// reached, and moving it would make it reachable.
fn has_duplicated_labels(cases: &[Node<'_>]) -> bool {
    let mut seen = std::collections::HashSet::new();
    cases.iter().any(|case| match case {
        Node::StmtCase(case) => case.cond.as_ref().is_some_and(|cond| !seen.insert(token_text(cond))),
        _ => false,
    })
}

/// For each case, whether the case with a body before it runs into it.
fn fallen_into_cases(cases: &[Node<'_>]) -> std::vec::Vec<bool> {
    let mut fallen_into = vec![false; cases.len()];
    let mut is_previous_falling_through = false;
    for (index, case) in cases.iter().enumerate() {
        let body = case_body(case).unwrap_or_default();
        let Some(last) = body.last() else {
            continue;
        };
        fallen_into[index] = is_previous_falling_through;
        is_previous_falling_through = !is_terminating(last);
    }
    fallen_into
}

/// Whether a statement ends the case the way Rector checks fall-through.
fn is_terminating(statement: &Node<'_>) -> bool {
    match statement {
        Node::StmtBreak(_) | Node::StmtContinue(_) | Node::StmtReturn(_) | Node::StmtThrow(_) => true,
        Node::StmtExpression(node) => matches!(node.expr, Some(Node::ExprThrow(_))),
        _ => false,
    }
}

/// Whether a case is the default or its label is a literal or a constant, so
/// matching it has no side effect.
fn is_static(case: &Node<'_>) -> bool {
    let Node::StmtCase(case) = case else {
        return true;
    };
    let cond = match &case.cond {
        Some(Node::ExprUnaryMinus(minus)) => minus.expr.as_ref(),
        cond => cond.as_ref(),
    };
    matches!(
        cond,
        Some(
            Node::ScalarString(_)
                | Node::ScalarLnumber(_)
                | Node::ScalarDnumber(_)
                | Node::ScalarEncapsed(_)
                | Node::ScalarHeredoc(_)
                | Node::ScalarMagicConstant(_)
                | Node::ExprConstFetch(_)
                | Node::ExprClassConstFetch(_)
        )
    )
}

fn is_default(case: &Node<'_>) -> bool {
    matches!(case, Node::StmtDefault(_))
}

fn is_empty(case: &Node<'_>) -> bool {
    case_body(case).is_none_or(<[Node<'_>]>::is_empty)
}

/// Writes a `case 'x';` label of a merged case as `case 'x':`, the way Rector
/// reprints it.
fn use_colon_separator<'a>(arena: &'a Arena, case: &mut Node<'a>) {
    if let Node::StmtCase(case) = case
        && let Some(separator) = case.case_separator_tkn
    {
        case.case_separator_tkn = Some(tokens::with_value(arena, separator, ":"));
    }
}

/// The statements of a case or default.
fn case_body<'t, 'a>(node: &'t Node<'a>) -> Option<&'t [Node<'a>]> {
    match node {
        Node::StmtCase(case) => Some(case.stmts.as_deref().unwrap_or_default()),
        Node::StmtDefault(default) => Some(default.stmts.as_deref().unwrap_or_default()),
        _ => None,
    }
}

fn take_body<'a>(node: &mut Node<'a>) -> Option<Vec<'a, Node<'a>>> {
    match node {
        Node::StmtCase(case) => case.stmts.take(),
        Node::StmtDefault(default) => default.stmts.take(),
        _ => None,
    }
}

fn set_body<'a>(node: &mut Node<'a>, body: Option<Vec<'a, Node<'a>>>) {
    match node {
        Node::StmtCase(case) => case.stmts = body,
        Node::StmtDefault(default) => default.stmts = body,
        _ => {}
    }
}

/// Whether two case bodies are written the same way, comments included, and
/// end in a statement that leaves the switch.
fn same_body(left: &[Node<'_>], right: &[Node<'_>]) -> bool {
    if left.len() != right.len() || !left.last().is_some_and(leaves_switch) {
        return false;
    }
    left.iter()
        .zip(right)
        .all(|(left, right)| token_text(left) == token_text(right) && comment_text(left) == comment_text(right))
}

/// Whether a statement never falls through to the next case.
fn leaves_switch(statement: &Node<'_>) -> bool {
    match statement {
        Node::StmtBreak(_) | Node::StmtContinue(_) | Node::StmtReturn(_) | Node::StmtThrow(_) | Node::StmtGoto(_) => {
            true
        }
        Node::StmtExpression(node) => matches!(node.expr, Some(Node::ExprExit(_) | Node::ExprThrow(_))),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveDuplicatedCaseInSwitch, source, expected);
    }

    #[test]
    fn merges_two_neighbouring_cases_returning_the_same_value() {
        check(
            "<?php\nswitch ($name) {\n    case 'clearHeader':\n        return $this->modifyHeader($node, 'remove');\n    case 'clearAllHeaders':\n        return $this->modifyHeader($node, 'replace');\n    case 'clearRawHeaders':\n        return $this->modifyHeader($node, 'replace');\n    case '...':\n        return 5;\n}",
            "<?php\nswitch ($name) {\n    case 'clearHeader':\n        return $this->modifyHeader($node, 'remove');\n    case 'clearAllHeaders':\n    case 'clearRawHeaders':\n        return $this->modifyHeader($node, 'replace');\n    case '...':\n        return 5;\n}",
        );
    }

    #[test]
    fn merges_cases_ending_in_break() {
        check(
            "<?php\nswitch ($value) {\n    case 1:\n        $result = 'a';\n        break;\n    case 2:\n        $result = 'a';\n        break;\n}",
            "<?php\nswitch ($value) {\n    case 1:\n    case 2:\n        $result = 'a';\n        break;\n}",
        );
    }

    #[test]
    fn merges_a_chain_of_three_identical_cases() {
        check(
            "<?php\nswitch ($value) {\n    case 1:\n        return 'a';\n    case 2:\n        return 'a';\n    case 3:\n        return 'a';\n}",
            "<?php\nswitch ($value) {\n    case 1:\n    case 2:\n    case 3:\n        return 'a';\n}",
        );
    }

    #[test]
    fn merges_across_an_empty_fall_through_label() {
        check(
            "<?php\nswitch ($value) {\n    case 1:\n        return 'a';\n    case 2:\n    case 3:\n        return 'a';\n}",
            "<?php\nswitch ($value) {\n    case 1:\n    case 2:\n    case 3:\n        return 'a';\n}",
        );
    }

    #[test]
    fn merges_a_case_into_the_default_after_it() {
        check(
            "<?php\nswitch ($value) {\n    case 1:\n        return 'a';\n    default:\n        return 'a';\n}",
            "<?php\nswitch ($value) {\n    case 1:\n    default:\n        return 'a';\n}",
        );
    }

    #[test]
    fn merges_break_only_cases() {
        check(
            "<?php\nswitch ($value) {\n    case 1:\n        break;\n    case 2:\n        break;\n}",
            "<?php\nswitch ($value) {\n    case 1:\n    case 2:\n        break;\n}",
        );
    }

    #[test]
    fn keeps_identical_cases_apart_when_a_case_between_has_a_call() {
        let source = "<?php\nswitch ($value) {\n    case 1:\n        return 'a';\n    case $this->resolve():\n        return 'b';\n    case 3:\n        return 'a';\n}";
        check(source, source);
    }

    #[test]
    fn moves_a_distant_string_case_up_behind_the_first_case_with_the_same_body() {
        check(
            "<?php\nswitch ($value) {\n    case 'a':\n        return 'A';\n    case 'b':\n        return 'B';\n    case 'c':\n        return 'A';\n}",
            "<?php\nswitch ($value) {\n    case 'a':\n    case 'c':\n        return 'A';\n    case 'b':\n        return 'B';\n}",
        );
    }

    #[test]
    fn moves_a_distant_case_down_in_front_of_the_default_with_the_same_body() {
        check(
            "<?php\nswitch ($value) {\n    case 'a':\n        return 'A';\n    case 'b':\n        return 'B';\n    case 'c':\n    default:\n        return 'A';\n}",
            "<?php\nswitch ($value) {\n    case 'b':\n        return 'B';\n    case 'a':\n    case 'c':\n    default:\n        return 'A';\n}",
        );
    }

    #[test]
    fn keeps_the_default_last_when_merging_a_distant_case_into_it() {
        check(
            "<?php\nswitch ($part) {\n    case 'max':\n        $new = 'max';\n\n        break;\n    case 'total':\n        $new = $parts[3];\n\n        break;\n    default:\n        $new = 'max';\n\n        break;\n}",
            "<?php\nswitch ($part) {\n    case 'total':\n        $new = $parts[3];\n\n        break;\n    case 'max':\n    default:\n        $new = 'max';\n\n        break;\n}",
        );
    }

    #[test]
    fn writes_a_semicolon_separator_of_a_merged_case_as_a_colon() {
        check(
            "<?php\nswitch ($value) {\n    case 'a';\n        return 'A';\n    case 'b':\n        return 'B';\n    case 'c':\n        return 'A';\n}",
            "<?php\nswitch ($value) {\n    case 'a':\n    case 'c':\n        return 'A';\n    case 'b':\n        return 'B';\n}",
        );
    }

    #[test]
    fn keeps_a_switch_with_a_repeated_label() {
        let source = "<?php\nswitch ($value) {\n    case 2:\n        return 'b';\n    case 3:\n        return 'c';\n    case 3:\n        return 'b';\n}";
        check(source, source);
    }

    #[test]
    fn moves_the_empty_cases_above_along_to_the_default() {
        check(
            "<?php\nswitch ($value) {\n    case E_ERROR:\n        return 'fatal';\n    case E_RECOVERABLE_ERROR:\n    case E_USER_ERROR:\n        return 'error';\n    case E_NOTICE:\n        return 'info';\n    default:\n        return 'error';\n}",
            "<?php\nswitch ($value) {\n    case E_ERROR:\n        return 'fatal';\n    case E_NOTICE:\n        return 'info';\n    case E_RECOVERABLE_ERROR:\n    case E_USER_ERROR:\n    default:\n        return 'error';\n}",
        );
    }

    #[test]
    fn keeps_an_empty_case_with_a_call_above_in_place() {
        let source = "<?php\nswitch ($value) {\n    case $this->resolve():\n    case 1:\n        return 'a';\n    case 2:\n        return 'b';\n    default:\n        return 'a';\n}";
        check(source, source);
    }

    #[test]
    fn moves_a_distant_int_case_up_behind_the_first_case_with_the_same_body() {
        check(
            "<?php\nswitch ($value) {\n    case 1:\n        return 'A';\n    case 2:\n        return 'B';\n    case 3:\n        return 'A';\n}",
            "<?php\nswitch ($value) {\n    case 1:\n    case 3:\n        return 'A';\n    case 2:\n        return 'B';\n}",
        );
    }

    #[test]
    fn moves_a_distant_case_up_behind_an_opening_default() {
        check(
            "<?php\nswitch ($value) {\n    default:\n        return 'A';\n    case 'b':\n        return 'B';\n    case 'c':\n        return 'A';\n}",
            "<?php\nswitch ($value) {\n    default:\n    case 'c':\n        return 'A';\n    case 'b':\n        return 'B';\n}",
        );
    }

    #[test]
    fn keeps_distant_cases_in_place_when_a_body_falls_through() {
        let source = "<?php\nswitch ($value) {\n    case 'a':\n        return 'A';\n    case 'b':\n        $count++;\n    case 'c':\n        return 'A';\n}";
        check(source, source);
    }

    #[test]
    fn keeps_identical_cases_that_fall_through() {
        let source = "<?php\nswitch ($value) {\n    case 1:\n        $count++;\n    case 2:\n        $count++;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_case_whose_break_is_conditional() {
        let source = "<?php\nswitch ($value) {\n    case 1:\n        if ($flag) {\n            break;\n        }\n        $count++;\n    case 2:\n        if ($flag) {\n            break;\n        }\n        $count++;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_cases_that_differ_only_in_comments() {
        let source = "<?php\nswitch ($value) {\n    case 1:\n        // first\n        break;\n    case 2:\n        // second\n        break;\n}";
        check(source, source);
    }
}
