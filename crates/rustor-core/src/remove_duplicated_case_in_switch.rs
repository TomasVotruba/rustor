//! Merges switch cases whose bodies are identical into one body shared by all
//! their labels. Neighbouring cases merge whenever the body ends in a statement
//! that never falls through. Cases further apart merge too, their labels moved
//! up behind the first one, or down in front of the default, only when every
//! body leaves the switch and every label is a distinct, non-numeric string
//! literal.

use php_parser::ast::{Arena, Node, StmtSwitch};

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
            if let Node::StmtSwitch(switch) = node {
                changed |= if can_reorder(switch.cases.as_deref().unwrap_or_default()) {
                    merge_across_switch(context.arena, switch)
                } else {
                    merge_neighbours(switch)
                };
            }
            true
        });
        changed
    }
}

/// Empties the body of each case whose next non-empty case repeats it, so its
/// label falls through to the same statements. Whether any body was emptied.
fn merge_neighbours(switch: &mut StmtSwitch<'_>) -> bool {
    let Some(cases) = switch.cases.as_deref_mut() else {
        return false;
    };
    let mut changed = false;
    let mut previous: Option<usize> = None;
    for index in 0..cases.len() {
        let Some(body) = case_body(&cases[index]) else {
            return changed;
        };
        if body.is_empty() {
            continue;
        }
        if let Some(previous_index) = previous
            && case_body(&cases[previous_index]).is_some_and(|previous_body| same_body(previous_body, body))
        {
            clear_body(&mut cases[previous_index]);
            changed = true;
        }
        previous = Some(index);
    }
    changed
}

/// Merges every later group of labels whose body repeats an earlier group's
/// with that group, keeping one copy of the body. The merged groups sit where
/// the first of them was, or where the default was, so the default stays
/// last. A group is a run of empty fall-through labels closed by a label with
/// a body. Whether any group was merged.
fn merge_across_switch<'a>(arena: &'a Arena, switch: &mut StmtSwitch<'a>) -> bool {
    let Some(cases) = switch.cases.as_mut() else {
        return false;
    };
    let mut changed = false;
    let groups = case_groups(cases);
    let mut merged = vec![false; groups.len()];
    let mut clusters: Vec<Vec<usize>> = Vec::new();
    for index in 0..groups.len() {
        if merged[index] {
            continue;
        }
        let mut cluster = vec![index];
        let mut body_owner = groups[index].end - 1;
        for later_index in index + 1..groups.len() {
            let later_owner = groups[later_index].end - 1;
            if merged[later_index] {
                continue;
            }
            let (Some(body), Some(later_body)) = (case_body(&cases[body_owner]), case_body(&cases[later_owner])) else {
                continue;
            };
            if body.is_empty() || !same_body(body, later_body) {
                continue;
            }
            clear_body(&mut cases[body_owner]);
            changed = true;
            body_owner = later_owner;
            merged[later_index] = true;
            cluster.push(later_index);
            use_colon_separator(arena, &mut cases[groups[index].clone()]);
            use_colon_separator(arena, &mut cases[groups[later_index].clone()]);
        }
        clusters.push(cluster);
    }
    let mut anchored: Vec<Option<Vec<usize>>> = vec![None; groups.len()];
    for cluster in clusters {
        let anchor = cluster
            .iter()
            .copied()
            .find(|&group| {
                cases[groups[group].clone()]
                    .iter()
                    .any(|case| matches!(case, Node::StmtDefault(_)))
            })
            .unwrap_or(cluster[0]);
        anchored[anchor] = Some(cluster);
    }
    let order: Vec<usize> = anchored
        .into_iter()
        .flatten()
        .flatten()
        .flat_map(|group| groups[group].clone())
        .collect();
    let mut taken: Vec<Option<Node<'a>>> = cases.drain(..).map(Some).collect();
    for index in order {
        if let Some(case) = taken[index].take() {
            cases.push(case);
        }
    }
    changed
}

/// Writes `case 'x';` labels of a merged group as `case 'x':`, the way Rector
/// reprints them.
fn use_colon_separator<'a>(arena: &'a Arena, group: &mut [Node<'a>]) {
    for case in group {
        if let Node::StmtCase(case) = case
            && let Some(separator) = case.case_separator_tkn
        {
            case.case_separator_tkn = Some(tokens::with_value(arena, separator, ":"));
        }
    }
}

/// Splits the cases into runs of empty labels each closed by a label with a
/// body; trailing empty labels form a last group of their own.
fn case_groups(cases: &[Node<'_>]) -> Vec<std::ops::Range<usize>> {
    let mut groups = Vec::new();
    let mut start = 0;
    for (index, case) in cases.iter().enumerate() {
        if case_body(case).is_some_and(|body| !body.is_empty()) {
            groups.push(start..index + 1);
            start = index + 1;
        }
    }
    if start < cases.len() {
        groups.push(start..cases.len());
    }
    groups
}

/// Whether the labels of a switch can change places without changing which
/// body a value runs: the switch opens with a case, every case label is a
/// distinct, non-numeric string literal, and every body leaves the switch.
fn can_reorder(cases: &[Node<'_>]) -> bool {
    if !matches!(cases.first(), Some(Node::StmtCase(_))) {
        return false;
    }
    let mut seen = std::collections::HashSet::new();
    for case in cases {
        let Some(body) = case_body(case) else {
            return false;
        };
        if body.last().is_some_and(|last| !leaves_switch(last)) {
            return false;
        }
        let Node::StmtCase(case) = case else {
            continue;
        };
        match plain_string_label(case.cond.as_ref()) {
            Some(value) if seen.insert(value) => {}
            _ => return false,
        }
    }
    true
}

/// A string literal label without escapes that is truthy and not even partly
/// numeric, so it loosely equals no other such label.
fn plain_string_label<'a>(node: Option<&Node<'a>>) -> Option<&'a [u8]> {
    let Some(Node::ScalarString(literal)) = node else {
        return None;
    };
    let value = literal.value.unwrap_or_default();
    if value.len() < 3 {
        return None;
    }
    let inner = &value[1..value.len() - 1];
    if inner.iter().any(|&character| character == b'\\' || character == b'$') {
        return None;
    }
    if inner
        .first()
        .is_some_and(|&character| matches!(character, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c))
    {
        return None;
    }
    let start = inner
        .iter()
        .position(|&character| character != b'+' && character != b'-')
        .unwrap_or(inner.len());
    let unsigned = &inner[start..];
    match unsigned {
        [] => None,
        [first, ..] if first.is_ascii_digit() => None,
        [b'.', second, ..] if second.is_ascii_digit() => None,
        _ => Some(inner),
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

fn clear_body(node: &mut Node<'_>) {
    match node {
        Node::StmtCase(case) => case.stmts = None,
        Node::StmtDefault(default) => default.stmts = None,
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
    fn keeps_identical_cases_that_are_not_neighbours() {
        let source = "<?php\nswitch ($value) {\n    case 1:\n        return 'a';\n    case 2:\n        return 'b';\n    case 3:\n        return 'a';\n}";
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
    fn keeps_distant_cases_with_numeric_string_labels_in_place() {
        let source = "<?php\nswitch ($value) {\n    case '1':\n        return 'A';\n    case '01':\n        return 'B';\n    case '1.0':\n        return 'A';\n}";
        check(source, source);
    }

    #[test]
    fn keeps_distant_cases_with_int_labels_in_place() {
        let source = "<?php\nswitch ($value) {\n    case 1:\n        return 'A';\n    case 2:\n        return 'B';\n    case 3:\n        return 'A';\n}";
        check(source, source);
    }

    #[test]
    fn keeps_distant_cases_in_place_when_the_switch_opens_with_default() {
        let source = "<?php\nswitch ($value) {\n    default:\n        return 'A';\n    case 'b':\n        return 'B';\n    case 'c':\n        return 'A';\n}";
        check(source, source);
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
