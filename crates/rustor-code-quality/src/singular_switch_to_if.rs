//! Rewrites a `switch` with a single branch. A lone `case` becomes an `if`
//! comparing the subject with `==`, the loose comparison the switch made -
//! unless one side is an int literal and the other provably an int, where `===`
//! compares alike. A lone `default` is unwrapped into the surrounding
//! statements when the dropped subject has no side effect. A `break;` directly
//! in the branch goes with the unreachable statements after it, and `break 2;`
//! becomes `break;`; a nested `break` or `continue` keeps the switch.

use std::collections::HashMap;

use php_parser::ast::{
    Arena, ExprBinaryEqual, ExprBinaryIdentical, ExprBrackets, IntoNode, Node, ScalarLnumber, StmtBreak, StmtIf,
    StmtStmtList, StmtSwitch, Vec as ArenaVec,
};
use php_parser::token::{Token, TokenId};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::flow::Type;
use rustor_base::rule::internal::nodeutil::{node_id, text};
use rustor_base::rule::internal::types::Types;
use rustor_base::rule::internal::{blankline, ifunwrap, keptcomments, nodewalk, sideeffect, tokens};

/// Turns a single-case switch into an if.
pub struct SingularSwitchToIf;

impl Rule for SingularSwitchToIf {
    fn name(&self) -> &'static str {
        "singular-switch-to-if"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let plans = plan(root, context);
        if plans.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        nodewalk::rewrite_statements(root, &mut |statements| {
            if !statements
                .iter()
                .any(|statement| plans.contains_key(&node_id(statement)))
            {
                return;
            }
            changed = true;
            let all = std::mem::replace(statements, ArenaVec::new_in(arena));
            let mut close_up_next = false;
            for mut statement in all {
                if std::mem::take(&mut close_up_next) {
                    blankline::close_up(arena, &mut statement);
                }
                let Some(&strict) = plans.get(&node_id(&statement)) else {
                    statements.push(statement);
                    continue;
                };
                let mut replacements = replace(arena, statement, strict);
                // Rector removes the switch and adds its several statements
                if let [first, others @ ..] = replacements.as_mut_slice()
                    && !others.is_empty()
                {
                    close_up_next = statements.is_empty();
                    blankline::place_added(arena, first, statements.is_empty(), true);
                    for other in others {
                        blankline::collapse_before(arena, other);
                    }
                }
                statements.extend(replacements);
            }
        });
        changed
    }
}

/// The switches to rewrite, by address, each with whether its case compares
/// strictly; a lone default compares nothing.
fn plan<'a>(root: &Node<'a>, context: &FileContext<'a>) -> HashMap<usize, bool> {
    let types = context.file_object_types(root);
    let mut plans = HashMap::new();
    nodewalk::inspect(root, &mut |node| {
        if let Some(strict) = decide(&types, node) {
            plans.insert(node_id(node), strict);
        }
        true
    });
    plans
}

fn decide(types: &Types<'_>, node: &Node<'_>) -> Option<bool> {
    let Node::StmtSwitch(switch) = node else {
        return None;
    };
    if switch.colon_tkn.is_some() {
        return None;
    }
    let [branch] = switch.cases.as_deref().unwrap_or_default() else {
        return None;
    };
    let (body, case_cond) = match branch {
        Node::StmtCase(branch) => (branch.stmts.as_deref().unwrap_or_default(), branch.cond.as_ref()),
        Node::StmtDefault(branch) => (branch.stmts.as_deref().unwrap_or_default(), None),
        _ => return None,
    };
    let all = body;
    let body = reachable(all);
    if has_loop_control(body) {
        return None;
    }

    // every comment must sit ahead of the switch, its branch or the dropped break, or inside a kept statement
    let mut kept_comments = nodewalk::token_comments(switch.switch_tkn);
    kept_comments.push_str(&nodewalk::token_comments(nodewalk::leading_token(branch)));
    for kept in body {
        kept_comments.push_str(&nodewalk::comment_text(kept));
    }
    kept_comments.push_str(&nodewalk::token_comments(
        all.get(body.len()).and_then(nodewalk::leading_token),
    ));
    if nodewalk::comment_text(node) != kept_comments {
        return None;
    }
    if body.first().is_some_and(|first| !starts_on_own_line(first)) {
        return None;
    }

    let Some(case_cond) = case_cond else {
        if body.is_empty() || !sideeffect::pure(switch.cond.as_ref()) {
            return None;
        }
        return Some(false);
    };
    if body.is_empty() {
        return None;
    }
    Some(compares_ints(types, switch.cond.as_ref()?, case_cond))
}

/// The statements the switch is replaced with.
fn replace<'a>(arena: &'a Arena, mut statement: Node<'a>, strict: bool) -> Vec<Node<'a>> {
    let switch_indent = nodewalk::indentation(&statement);
    let Node::StmtSwitch(switch) = &mut statement else {
        return vec![statement];
    };
    let Some(mut branch) = switch.cases.as_mut().and_then(|cases| cases.pop()) else {
        return Vec::new();
    };
    let branch_comments = keptcomments::leading(arena, &[&branch], &switch_indent);
    let (statements, case_cond) = match &mut branch {
        Node::StmtCase(branch) => (branch.stmts.take(), branch.cond.take()),
        Node::StmtDefault(branch) => (branch.stmts.take(), None),
        _ => return Vec::new(),
    };
    let mut body: Vec<Node<'a>> = statements.into_iter().flatten().collect();
    let kept = reachable(body.as_slice()).len();
    let break_comment = body
        .get(kept)
        .and_then(nodewalk::leading_token)
        .filter(|token| !nodewalk::token_comments(Some(token)).is_empty())
        .map(|token| ifunwrap::comment_statement(arena, token, true).0);
    body.truncate(kept);
    body.extend(break_comment);
    for statement in &mut body {
        if let Node::StmtBreak(break_statement) = statement
            && let Some(levels) = break_levels(break_statement)
        {
            break_statement.expr = (levels > 2).then(|| {
                let number = tokens::token(arena, TokenId::T_LNUMBER, &(levels - 1).to_string());
                ScalarLnumber {
                    number_tkn: Some(tokens::with_trivia(arena, number, tokens::whitespace(arena, " "))),
                    value: number.value,
                    ..Default::default()
                }
                .node(arena)
            });
        }
    }
    match case_cond {
        None => unwrap_default(arena, switch, body, &branch_comments, &switch_indent),
        Some(case_cond) => {
            let mut if_statement = build_if(arena, switch, case_cond, body, &switch_indent, strict);
            keptcomments::append(arena, &mut if_statement, &branch_comments);
            vec![if_statement]
        }
    }
}

/// Lifts the statements of a lone default into the list the switch stood in,
/// the first one taking over the leading trivia of the switch and the comments of the branch.
fn unwrap_default<'a>(
    arena: &'a Arena,
    switch: &StmtSwitch<'a>,
    mut body: Vec<Node<'a>>,
    branch_comments: &[Token<'a>],
    switch_indent: &str,
) -> Vec<Node<'a>> {
    let Some(first) = body.first() else {
        return body;
    };
    let from = nodewalk::indentation(first);
    for statement in &mut body {
        nodewalk::reindent(arena, statement, &from, switch_indent);
    }
    if let Some(first) = body.first_mut() {
        let mut trivia: Vec<_> = switch
            .switch_tkn
            .and_then(|token| token.free_floating)
            .unwrap_or_default()
            .to_vec();
        for comment in branch_comments {
            trivia.push(*comment);
            trivia.extend_from_slice(tokens::whitespace(arena, &format!("\n{switch_indent}")).unwrap_or_default());
        }
        let own = nodewalk::leading_token(first)
            .and_then(|leading| leading.free_floating)
            .unwrap_or_default();
        trivia.extend_from_slice(own.get(1..).unwrap_or_default());
        let trivia: &'a [Token<'a>] = arena.alloc_slice_copy(&trivia);
        nodewalk::set_leading_trivia(arena, first, Some(trivia));
    }
    body
}

fn build_if<'a>(
    arena: &'a Arena,
    switch: &mut StmtSwitch<'a>,
    case_cond: Node<'a>,
    mut body: Vec<Node<'a>>,
    switch_indent: &str,
    strict: bool,
) -> Node<'a> {
    let body_indent = format!("{switch_indent}{}", indent_unit(switch_indent));
    let from = body.first().map(nodewalk::indentation).unwrap_or_default();
    for statement in &mut body {
        nodewalk::reindent(arena, statement, &from, &body_indent);
    }

    let subject = switch.cond.take().map(|cond| wrap_loose(arena, cond));
    let mut case_value = wrap_loose(arena, case_cond);
    nodewalk::set_leading_trivia(arena, &mut case_value, tokens::whitespace(arena, " "));
    let space = || tokens::whitespace(arena, " ");
    let condition = if strict {
        ExprBinaryIdentical {
            left: subject,
            op_tkn: Some(tokens::with_trivia(
                arena,
                tokens::token(arena, TokenId::T_IS_IDENTICAL, "==="),
                space(),
            )),
            right: Some(case_value),
            ..Default::default()
        }
        .node(arena)
    } else {
        ExprBinaryEqual {
            left: subject,
            op_tkn: Some(tokens::with_trivia(
                arena,
                tokens::token(arena, TokenId::T_IS_EQUAL, "=="),
                space(),
            )),
            right: Some(case_value),
            ..Default::default()
        }
        .node(arena)
    };

    let mut statements = ArenaVec::new_in(arena);
    statements.extend(body);
    StmtIf {
        if_tkn: Some(tokens::with_trivia(
            arena,
            tokens::token(arena, TokenId::T_IF, "if"),
            switch.switch_tkn.and_then(|token| token.free_floating),
        )),
        open_parenthesis_tkn: switch.open_parenthesis_tkn,
        cond: Some(condition),
        close_parenthesis_tkn: switch.close_parenthesis_tkn,
        stmt: Some(
            StmtStmtList {
                open_curly_bracket_tkn: switch.open_curly_bracket_tkn,
                stmts: Some(statements),
                close_curly_bracket_tkn: switch.close_curly_bracket_tkn,
                ..Default::default()
            }
            .node(arena),
        ),
        ..Default::default()
    }
    .node(arena)
}

/// Whether `==` and `===` agree on the two operands: one is an int literal and
/// the other provably an int.
fn compares_ints(types: &Types<'_>, left: &Node<'_>, right: &Node<'_>) -> bool {
    if is_small_int_literal(right) {
        return types.bound(left).is_some_and(Type::is_int);
    }
    if is_small_int_literal(left) {
        return types.bound(right).is_some_and(Type::is_int);
    }
    false
}

fn is_small_int_literal(expr: &Node<'_>) -> bool {
    let expr = match expr {
        Node::ExprUnaryMinus(negative) => match negative.expr.as_ref() {
            Some(inner) => inner,
            None => return false,
        },
        _ => expr,
    };
    let Node::ScalarLnumber(number) = expr else {
        return false;
    };
    parse_int(&text(number.value).replace('_', "")).is_some_and(|value| value < 1 << 53)
}

/// Reads an integer like Go's `strconv.ParseInt(text, 0, 64)`: a `0x`, `0b`,
/// `0o` or bare `0` prefix picks the base.
fn parse_int(text: &str) -> Option<i64> {
    let lower = text.to_ascii_lowercase();
    let (radix, digits) = if let Some(rest) = lower.strip_prefix("0x") {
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
    if digits.is_empty() || !digits.chars().all(|digit| digit.is_digit(radix)) {
        return None;
    }
    i64::from_str_radix(digits, radix).ok()
}

/// The statements ahead of the first `break;` directly in the branch, which only leaves the switch.
fn reachable<'t, 'a>(body: &'t [Node<'a>]) -> &'t [Node<'a>] {
    let end = body.iter().position(
        |statement| matches!(statement, Node::StmtBreak(break_statement) if break_levels(break_statement) == Some(1)),
    );
    &body[..end.unwrap_or(body.len())]
}

/// How many structures a break leaves; none when it is not a plain number.
fn break_levels(break_statement: &StmtBreak<'_>) -> Option<i64> {
    match &break_statement.expr {
        None => Some(1),
        Some(Node::ScalarLnumber(number)) => parse_int(text(number.value)),
        Some(_) => None,
    }
}

/// Whether a break or continue would target the switch or a loop around it,
/// skipping nested functions and classes, whose own scope it is, and a break
/// directly in the branch, which `replace` lowers by one level.
fn has_loop_control(body: &[Node<'_>]) -> bool {
    let mut found = false;
    for statement in body {
        if matches!(statement, Node::StmtBreak(break_statement) if break_levels(break_statement).is_some()) {
            continue;
        }
        nodewalk::inspect(statement, &mut |node| {
            match node {
                Node::StmtBreak(_) | Node::StmtContinue(_) => found = true,
                Node::StmtFunction(_)
                | Node::ExprClosure(_)
                | Node::ExprArrowFunction(_)
                | Node::StmtClass(_)
                | Node::StmtClassMethod(_) => return false,
                _ => {}
            }
            !found
        });
    }
    found
}

/// Parenthesizes an operand that would not stay whole beside `==`.
fn wrap_loose<'a>(arena: &'a Arena, mut operand: Node<'a>) -> Node<'a> {
    if matches!(
        operand,
        Node::ExprVariable(_)
            | Node::ExprPropertyFetch(_)
            | Node::ExprNullsafePropertyFetch(_)
            | Node::ExprStaticPropertyFetch(_)
            | Node::ExprArrayDimFetch(_)
            | Node::ExprConstFetch(_)
            | Node::ExprClassConstFetch(_)
            | Node::ExprFunctionCall(_)
            | Node::ExprMethodCall(_)
            | Node::ExprNullsafeMethodCall(_)
            | Node::ExprStaticCall(_)
            | Node::ExprBrackets(_)
            | Node::ScalarString(_)
            | Node::ScalarLnumber(_)
            | Node::ScalarDnumber(_)
            | Node::ScalarEncapsed(_)
            | Node::ExprArray(_)
            | Node::ExprBinaryConcat(_)
            | Node::ExprBinaryPlus(_)
            | Node::ExprBinaryMinus(_)
            | Node::ExprBinaryMul(_)
            | Node::ExprBinaryDiv(_)
            | Node::ExprBinaryMod(_)
    ) {
        return operand;
    }
    let trivia = nodewalk::leading_token(&operand).and_then(|leading| leading.free_floating);
    nodewalk::set_leading_trivia(arena, &mut operand, None);
    ExprBrackets {
        open_parenthesis_tkn: Some(tokens::with_trivia(arena, tokens::char_token(arena, b'('), trivia)),
        expr: Some(operand),
        close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
        ..Default::default()
    }
    .node(arena)
}

fn starts_on_own_line(statement: &Node<'_>) -> bool {
    nodewalk::leading_token(statement)
        .and_then(|leading| leading.free_floating)
        .and_then(|trivia| trivia.first())
        .is_some_and(|first| first.id == TokenId::T_WHITESPACE && first.bytes().contains(&b'\n'))
}

fn indent_unit(indent: &str) -> &'static str {
    if indent.starts_with('\t') { "\t" } else { "    " }
}

#[cfg(test)]
mod tests {
    use super::SingularSwitchToIf;
    use rustor_base::testing::assert_rule;

    fn assert(source: &str, expected: &str) {
        assert_rule(&SingularSwitchToIf, source, expected);
    }

    #[test]
    fn turns_a_single_case_into_a_loose_if() {
        assert(
            r"<?php
function run($value)
{
    $result = 1;
    switch ($value) {
        case 100:
        $result = 1000;
    }

    return $result;
}",
            r"<?php
function run($value)
{
    $result = 1;
    if ($value == 100) {
        $result = 1000;
    }

    return $result;
}",
        );
    }

    #[test]
    fn drops_the_trailing_break_and_reindents_a_nested_block() {
        assert(
            r"<?php
function run($value)
{
    switch ($value) {
        case 'a':
            // keep me
            $callback = function () {
                return 1;
            };
            break;
    }
}",
            r"<?php
function run($value)
{
    if ($value == 'a') {
        // keep me
        $callback = function () {
            return 1;
        };
    }
}",
        );
    }

    #[test]
    fn unwraps_a_lone_default() {
        assert(
            r"<?php
function run($value)
{
    $result = 1;
    switch ($value) {
        default:
            $result = 1000;
            break;
    }

    return $result;
}",
            r"<?php
function run($value)
{
    $result = 1;
    $result = 1000;

    return $result;
}",
        );
    }

    #[test]
    fn parenthesizes_a_case_value_that_binds_looser_than() {
        assert(
            "<?php\nswitch ($value) {\n    case $a ?: $b:\n        echo 1;\n}",
            "<?php\nif ($value == ($a ?: $b)) {\n    echo 1;\n}",
        );
    }

    #[test]
    fn compares_strictly_an_int_parameter_with_an_int_literal() {
        assert(
            "<?php\nfunction run(int $value) {\n    switch ($value) {\n        case 100:\n            return 1;\n    }\n}",
            "<?php\nfunction run(int $value) {\n    if ($value === 100) {\n        return 1;\n    }\n}",
        );
    }

    #[test]
    fn compares_strictly_an_int_literal_subject_with_an_int_parameter_case() {
        assert(
            "<?php\nfunction run(int $value) {\n    switch (1) {\n        case $value:\n            return 1;\n    }\n}",
            "<?php\nfunction run(int $value) {\n    if (1 === $value) {\n        return 1;\n    }\n}",
        );
    }

    #[test]
    fn keeps_loose_an_untyped_parameter() {
        assert(
            "<?php\nfunction run($value) {\n    switch ($value) {\n        case 100:\n            return 1;\n    }\n}",
            "<?php\nfunction run($value) {\n    if ($value == 100) {\n        return 1;\n    }\n}",
        );
    }

    #[test]
    fn keeps_loose_a_nullable_or_float_parameter() {
        assert(
            "<?php\nfunction run(?int $value, float $other) {\n    switch ($value) {\n        case 100:\n            return 1;\n    }\n    switch ($other) {\n        case 100:\n            return 2;\n    }\n}",
            "<?php\nfunction run(?int $value, float $other) {\n    if ($value == 100) {\n        return 1;\n    }\n    if ($other == 100) {\n        return 2;\n    }\n}",
        );
    }

    #[test]
    fn compares_strictly_an_int_parameter_passed_by_reference() {
        assert(
            "<?php\nfunction run(int &$value) {\n    switch ($value) {\n        case 100:\n            return 1;\n    }\n}",
            "<?php\nfunction run(int &$value) {\n    if ($value === 100) {\n        return 1;\n    }\n}",
        );
    }

    #[test]
    fn keeps_loose_an_int_parameter_reassigned_to_a_string() {
        assert(
            "<?php\nfunction run(int $value) {\n    $value = (string) $value;\n    switch ($value) {\n        case 100:\n            return 1;\n    }\n}",
            "<?php\nfunction run(int $value) {\n    $value = (string) $value;\n    if ($value == 100) {\n        return 1;\n    }\n}",
        );
    }

    #[test]
    fn keeps_loose_a_string_or_huge_int_case() {
        assert(
            "<?php\nfunction run(int $value) {\n    switch ($value) {\n        case '100':\n            return 1;\n    }\n    switch ($value) {\n        case 9007199254740993:\n            return 2;\n    }\n}",
            "<?php\nfunction run(int $value) {\n    if ($value == '100') {\n        return 1;\n    }\n    if ($value == 9007199254740993) {\n        return 2;\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_lone_default_whose_subject_has_a_side_effect() {
        assert(
            "<?php\nswitch ($this->next()) {\n    default:\n        echo 1;\n}",
            "<?php\nswitch ($this->next()) {\n    default:\n        echo 1;\n}",
        );
    }

    #[test]
    fn keeps_a_nested_break() {
        assert(
            "<?php\nswitch ($a) {\n    case $b:\n        if (!$c) {\n            break;\n        }\n        echo 1;\n        break;\n}",
            "<?php\nswitch ($a) {\n    case $b:\n        if (!$c) {\n            break;\n        }\n        echo 1;\n        break;\n}",
        );
    }

    #[test]
    fn drops_the_unreachable_statements_after_a_break() {
        assert(
            "<?php\nswitch ($a) {\n    case 1:\n        echo 1;\n        break;\n        echo 2;\n}",
            "<?php\nif ($a == 1) {\n    echo 1;\n}",
        );
    }

    #[test]
    fn lowers_a_break_out_of_the_loops_around() {
        assert(
            "<?php\nforeach ($items as $item) {\n    switch ($item) {\n        default:\n            echo $item;\n            break 2;\n    }\n    echo 'next';\n}",
            "<?php\nforeach ($items as $item) {\n    echo $item;\n    break;\n    echo 'next';\n}",
        );
        assert(
            "<?php\nwhile (true) {\n    while (true) {\n        switch ($a) {\n            case 1:\n                echo 1;\n                break 3;\n        }\n    }\n}",
            "<?php\nwhile (true) {\n    while (true) {\n        if ($a == 1) {\n            echo 1;\n            break 2;\n        }\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_continue_and_an_empty_default() {
        for source in [
            "<?php\nforeach ($items as $a) {\n    switch ($a) {\n        case 1:\n            echo 1;\n            continue 2;\n    }\n}",
            "<?php\nswitch ($a) {\n    default:\n        break;\n}",
        ] {
            assert(source, source);
        }
    }

    #[test]
    fn keeps_a_switch_with_two_cases() {
        assert(
            "<?php\nswitch ($a) {\n    case 1:\n        echo 1;\n        break;\n    case 2:\n        echo 2;\n}",
            "<?php\nswitch ($a) {\n    case 1:\n        echo 1;\n        break;\n    case 2:\n        echo 2;\n}",
        );
    }

    #[test]
    fn moves_the_comments_of_the_branch_and_the_break() {
        assert(
            "<?php\n// check\nswitch ($a) {\n    // the only one\n    case 1:\n        // body\n        echo 1;\n        // done\n        break;\n}",
            "<?php\n// check\n// the only one\nif ($a == 1) {\n    // body\n    echo 1;\n    // done\n}",
        );
        assert(
            "<?php\n$b = 1;\n// check\nswitch ($a) {\n    // always\n    default:\n        // body\n        echo 1;\n        // done\n        break;\n}\n\necho 2;",
            "<?php\n$b = 1;\n// check\n// always\n// body\necho 1;\n// done\n\necho 2;",
        );
    }

    #[test]
    fn keeps_a_comment_elsewhere() {
        let source =
            "<?php\nswitch ($a) {\n    case 1: // the only one\n        echo 1;\n        break;\n    // last\n}";
        assert(source, source);
    }
}
