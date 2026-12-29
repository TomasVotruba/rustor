//! Removes `if`, `elseif` and `else` blocks that do nothing. An empty `else`
//! goes, then empty trailing `elseif` branches with a side-effect-free
//! condition, then an empty `if` with no other branch and a side-effect-free
//! condition. An empty `if` followed only by an `else` becomes the negated `if`
//! carrying the else body; one followed by a single `elseif` folds into
//! `if (!a && b)`, as long as its condition at most changes a variable, which
//! the folded condition still does. An empty `elseif` with a later branch stays,
//! as it stops the later ones from running. Only brace-delimited blocks without
//! comments are touched. A rewritten if is laid out as Rector's printer reprints it.

use php_parser::ast::{
    Arena, ExprBinaryBooleanAnd, ExprBinaryEqual, ExprBinaryIdentical, ExprBinaryNotEqual, ExprBinaryNotIdentical,
    ExprBooleanNot, IntoNode, Node, StmtIf, Vec,
};
use php_parser::token::{Token, TokenId};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::{comment_text, inspect_mut, leading_token, set_leading_trivia};
use rustor_base::rule::internal::reprint::{
    BOOLEAN_NOT, MAX_PRECEDENCE, binary_precedence, print_operand, reprint_binary, unwrap_brackets, unwrapped,
};
use rustor_base::rule::internal::sideeffect;
use rustor_base::rule::internal::tokens;

/// Removes empty if, elseif and else blocks.
#[derive(Default)]
pub struct RemoveDeadIfBlock;

impl RemoveDeadIfBlock {
    pub fn new() -> Self {
        RemoveDeadIfBlock
    }
}

impl Rule for RemoveDeadIfBlock {
    fn name(&self) -> &'static str {
        "remove-dead-if-block"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let statements = match node {
                Node::Root(node) => &mut node.stmts,
                Node::StmtStmtList(node) => &mut node.stmts,
                Node::StmtFunction(node) => &mut node.stmts,
                Node::ExprClosure(node) => &mut node.stmts,
                Node::StmtNamespace(node) => &mut node.stmts,
                Node::StmtCase(node) => &mut node.stmts,
                Node::StmtDefault(node) => &mut node.stmts,
                _ => return true,
            };
            if let Some(statements) = statements {
                changed |= trim(arena, statements);
            }
            true
        });
        changed
    }
}

/// Simplifies and drops the dead ifs of one block, reporting whether anything changed.
fn trim<'a>(arena: &'a Arena, statements: &mut Vec<'a, Node<'a>>) -> bool {
    let mut changed = false;
    let mut removed = std::vec::Vec::with_capacity(statements.len());
    let mut kept_count = 0;
    for index in 0..statements.len() {
        if !simplify(arena, &mut statements[index], &mut changed) {
            removed.push(false);
            kept_count += 1;
            continue;
        }
        removed.push(true);
        // a statement kept ahead of the removed one keeps the next one's blank line
        if kept_count == 0 {
            inherit_leading_whitespace(arena, statements, index);
        }
    }
    if !removed.contains(&true) {
        return changed;
    }
    let all = std::mem::replace(statements, Vec::new_in(arena));
    statements.extend(
        all.into_iter()
            .zip(removed)
            .filter(|(_, removed)| !removed)
            .map(|(kept, _)| kept),
    );
    true
}

/// Drops the dead branches of an `if` in place and tells whether the whole
/// statement is left doing nothing; sets changed when it rewrote the if.
fn simplify<'a>(arena: &'a Arena, node: &mut Node<'a>, changed: &mut bool) -> bool {
    let Node::StmtIf(if_node) = node else {
        return false;
    };
    if !matches!(if_node.stmt, Some(Node::StmtStmtList(_))) || if_node.colon_tkn.is_some() {
        return false;
    }
    *changed |= drop_empty_else(if_node);
    *changed |= drop_empty_trailing_else_ifs(if_node);

    let body_len = statement_count(if_node.stmt.as_ref());
    let else_if_len = if_node.else_if.as_ref().map_or(0, |else_ifs| else_ifs.len());
    if body_len == 0 && else_if_len == 1 && if_node.r#else.is_none() {
        *changed |= fold_into_else_if(arena, if_node);
        return false;
    }
    if body_len != 0 || else_if_len != 0 {
        return false;
    }
    if if_node.r#else.is_none() {
        let pure = sideeffect::pure(if_node.cond.as_ref());
        return pure && comment_text(node).is_empty();
    }
    let Some(Node::StmtElse(else_node)) = &if_node.r#else else {
        return false;
    };
    if if_node.stmt.as_ref().is_some_and(|body| !comment_text(body).is_empty())
        || has_comment(else_node.else_tkn)
        || !matches!(else_node.stmt, Some(Node::StmtStmtList(_)))
    {
        return false;
    }
    let taken_else = if_node.r#else.take();
    *changed |= taken_else.is_some();
    let Some(Node::StmtElse(else_node)) = taken_else else {
        return false;
    };
    let Some(mut else_body) = else_node.stmt.take() else {
        return false;
    };
    set_open_curly_trivia(arena, &mut else_body, tokens::whitespace(arena, " "));
    if let Some(cond) = if_node.cond.take() {
        if_node.cond = Some(negate(arena, cond, MAX_PRECEDENCE));
    }
    if_node.stmt = Some(else_body);
    reprint_header(arena, if_node);
    false
}

fn statement_count(body: Option<&Node<'_>>) -> usize {
    match body {
        Some(Node::StmtStmtList(list)) => list.stmts.as_ref().map_or(0, |stmts| stmts.len()),
        _ => 1,
    }
}

fn set_open_curly_trivia<'a>(arena: &'a Arena, body: &mut Node<'a>, trivia: tokens::Trivia<'a>) {
    if let Node::StmtStmtList(list) = body
        && let Some(token) = list.open_curly_bracket_tkn
    {
        list.open_curly_bracket_tkn = Some(tokens::with_trivia(arena, token, trivia));
    }
}

/// Turns `if (a) {} elseif (b) {...}` into `if (!a && b) {...}`, reporting whether it touched the if.
fn fold_into_else_if<'a>(arena: &'a Arena, if_node: &mut StmtIf<'a>) -> bool {
    let Some(Node::StmtElseIf(else_if)) = if_node.else_if.as_ref().and_then(|else_ifs| else_ifs.first()) else {
        return false;
    };
    // the condition keeps running ahead of the elseif one, so only its own assignment counts as a side effect
    if else_if.colon_tkn.is_some()
        || if_node
            .cond
            .as_ref()
            .is_some_and(|cond| matches!(unwrapped(cond), Node::ExprAssign(_)))
        || !sideeffect::pure_but_writes(if_node.cond.as_ref())
    {
        return false;
    }
    if !matches!(else_if.stmt, Some(Node::StmtStmtList(_)))
        || has_comment(if_node.if_tkn)
        || if_node.stmt.as_ref().is_some_and(|body| !comment_text(body).is_empty())
        || has_comment(else_if.else_if_tkn)
    {
        return false;
    }
    let Some(Node::StmtElseIf(else_if)) = if_node.else_if.take().and_then(|else_ifs| else_ifs.into_iter().next())
    else {
        return true;
    };
    let (Some(else_if_cond), Some(mut else_if_body), Some(cond)) =
        (else_if.cond.take(), else_if.stmt.take(), if_node.cond.take())
    else {
        return true;
    };
    set_open_curly_trivia(arena, &mut else_if_body, tokens::whitespace(arena, " "));
    let mut folded = ExprBinaryBooleanAnd {
        left: Some(negate(arena, cond, BOOLEAN_AND_LEFT)),
        op_tkn: Some(tokens::token(arena, TokenId::T_BOOLEAN_AND, "&&")),
        right: Some(else_if_cond),
        ..Default::default()
    }
    .node(arena);
    reprint_binary(arena, &mut folded, MAX_PRECEDENCE);
    if_node.cond = Some(folded);
    if_node.stmt = Some(else_if_body);
    reprint_header(arena, if_node);
    true
}

/// Lays out `if (cond) {` the way Rector's printer reprints a rewritten if.
fn reprint_header<'a>(arena: &'a Arena, if_node: &mut StmtIf<'a>) {
    if let Some(token) = if_node.open_parenthesis_tkn {
        if_node.open_parenthesis_tkn = Some(tokens::with_trivia(arena, token, tokens::whitespace(arena, " ")));
    }
    if let Some(cond) = if_node.cond.as_mut() {
        set_leading_trivia(arena, cond, None);
    }
    if let Some(token) = if_node.close_parenthesis_tkn {
        if_node.close_parenthesis_tkn = Some(tokens::with_trivia(arena, token, None));
    }
}

fn drop_empty_else(if_node: &mut StmtIf<'_>) -> bool {
    if let Some(else_node @ Node::StmtElse(_)) = &if_node.r#else
        && let Node::StmtElse(else_inner) = else_node
        && is_empty_block(else_inner.stmt.as_ref())
        && comment_text(else_node).is_empty()
    {
        if_node.r#else = None;
        return true;
    }
    false
}

/// Removes empty elseif branches from the end of an if that has no else, reporting whether it removed any.
fn drop_empty_trailing_else_ifs(if_node: &mut StmtIf<'_>) -> bool {
    if if_node.r#else.is_some() {
        return false;
    }
    let Some(else_ifs) = &mut if_node.else_if else {
        return false;
    };
    let mut changed = false;
    while let Some(last) = else_ifs.last() {
        let Node::StmtElseIf(else_if) = last else {
            return changed;
        };
        if !is_empty_block(else_if.stmt.as_ref())
            || !sideeffect::pure(else_if.cond.as_ref())
            || !comment_text(last).is_empty()
        {
            return changed;
        }
        else_ifs.pop();
        changed = true;
    }
    changed
}

fn is_empty_block(node: Option<&Node<'_>>) -> bool {
    matches!(node, Some(Node::StmtStmtList(list)) if list.stmts.as_ref().is_none_or(|stmts| stmts.is_empty()))
}

fn has_comment(carrier: Option<&Token<'_>>) -> bool {
    carrier
        .and_then(|carrier| carrier.free_floating)
        .unwrap_or_default()
        .iter()
        .any(|trivia| trivia.id == TokenId::T_COMMENT || trivia.id == TokenId::T_DOC_COMMENT)
}

/// The logical negation of a condition, as Rector's `ConditionInverter` builds it and its printer lays it out:
/// `!$a` loses its `!`, `==` and `===` flip to `!=` and `!==` and back, anything else gets a `!`. The
/// precedence is the one of the operator left of the negation.
fn negate<'a>(arena: &'a Arena, condition: Node<'a>, lhs_precedence: i32) -> Node<'a> {
    match unwrap_brackets(condition) {
        Node::ExprBooleanNot(boolean_not) => match boolean_not.expr.take() {
            Some(inner) => unwrap_brackets(inner),
            None => Node::ExprBooleanNot(boolean_not),
        },
        condition => match invert_comparison(arena, condition) {
            Ok(mut inverted) => {
                reprint_binary(arena, &mut inverted, lhs_precedence);
                inverted
            }
            Err(condition) => {
                let reprinted = binary_precedence(&condition).is_some();
                let mut expr = print_operand(arena, condition, reprinted, BOOLEAN_NOT, lhs_precedence);
                set_leading_trivia(arena, &mut expr, None);
                ExprBooleanNot {
                    exclamation_tkn: Some(tokens::char_token(arena, b'!')),
                    expr: Some(expr),
                    ..Default::default()
                }
                .node(arena)
            }
        },
    }
}

/// Flips `===` to `!==` and back, `==` to `!=` and back; gives the condition back unchanged otherwise, and
/// when an operand is a `||`, which Rector's `BinaryOpManipulator` leaves alone.
fn invert_comparison<'a>(arena: &'a Arena, condition: Node<'a>) -> Result<Node<'a>, Node<'a>> {
    let operator = |token: Option<&'a Token<'a>>, id: TokenId, value: &str| {
        Some(tokens::with_trivia(
            arena,
            tokens::token(arena, id, value),
            token.and_then(|token| token.free_floating),
        ))
    };
    Ok(match condition {
        Node::ExprBinaryIdentical(expr) if !has_or_operand(&expr.left, &expr.right) => ExprBinaryNotIdentical {
            left: expr.left.take(),
            op_tkn: operator(expr.op_tkn, TokenId::T_IS_NOT_IDENTICAL, "!=="),
            right: expr.right.take(),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinaryNotIdentical(expr) if !has_or_operand(&expr.left, &expr.right) => ExprBinaryIdentical {
            left: expr.left.take(),
            op_tkn: operator(expr.op_tkn, TokenId::T_IS_IDENTICAL, "==="),
            right: expr.right.take(),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinaryEqual(expr) if !has_or_operand(&expr.left, &expr.right) => ExprBinaryNotEqual {
            left: expr.left.take(),
            op_tkn: operator(expr.op_tkn, TokenId::T_IS_NOT_EQUAL, "!="),
            right: expr.right.take(),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinaryNotEqual(expr) if !has_or_operand(&expr.left, &expr.right) => ExprBinaryEqual {
            left: expr.left.take(),
            op_tkn: operator(expr.op_tkn, TokenId::T_IS_EQUAL, "=="),
            right: expr.right.take(),
            ..Default::default()
        }
        .node(arena),
        other => return Err(other),
    })
}

/// Whether an operand of a comparison is a `||`.
fn has_or_operand(left: &Option<Node<'_>>, right: &Option<Node<'_>>) -> bool {
    let is_or = |operand: &Option<Node<'_>>| {
        operand
            .as_ref()
            .is_some_and(|operand| matches!(unwrapped(operand), Node::ExprBinaryBooleanOr(_)))
    };
    is_or(left) || is_or(right)
}

/// php-parser's precedence of the left operand of `&&`.
const BOOLEAN_AND_LEFT: i32 = 121;

/// Hands the whitespace ahead of a removed statement to the statement after
/// it, unless that one carries a comment.
fn inherit_leading_whitespace<'a>(arena: &'a Arena, statements: &mut [Node<'a>], removed_index: usize) {
    if removed_index + 1 >= statements.len() {
        return;
    }
    let Some(removed) = leading_token(&statements[removed_index]) else {
        return;
    };
    let next = &mut statements[removed_index + 1];
    if leading_token(next).is_none_or(|next_token| has_comment(Some(next_token))) {
        return;
    }
    set_leading_trivia(arena, next, removed.free_floating);
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveDeadIfBlock::new(), source, expected);
    }

    #[test]
    fn removes_empty_branches_and_negates_an_empty_if_with_an_else() {
        check(
            r"<?php
class SomeClass
{
    public function run($value, $differentValue)
    {
        if ($value) {
        } elseif ($differentValue) {
        } else {
        }

        if ($differentValue) {
            echo 'different';
        } elseif ($value) {
        } else {
        }

        if ($value === 1) {
        } else {
            echo 'value';
        }

        return $differentValue;
    }
}",
            r"<?php
class SomeClass
{
    public function run($value, $differentValue)
    {
        if ($differentValue) {
            echo 'different';
        }

        if ($value !== 1) {
            echo 'value';
        }

        return $differentValue;
    }
}",
        );
    }

    #[test]
    fn keeps_the_blank_line_ahead_of_the_statement_after_a_removed_if() {
        check(
            "<?php\nfunction run($value)\n{\n    $value = 5;\n    if ($value) {\n    }\n\n    return $value;\n}",
            "<?php\nfunction run($value)\n{\n    $value = 5;\n\n    return $value;\n}",
        );
    }

    #[test]
    fn drops_the_negation_of_a_negated_condition() {
        check(
            "<?php\nif (!$value) {\n} else {\n    echo 1;\n}",
            "<?php\nif ($value) {\n    echo 1;\n}",
        );
    }

    #[test]
    fn negates_a_call_condition_without_parentheses() {
        check(
            "<?php\nif (is_file($path)) {\n} else {\n    echo 1;\n}",
            "<?php\nif (!is_file($path)) {\n    echo 1;\n}",
        );
    }

    #[test]
    fn keeps_an_empty_if_whose_condition_has_a_side_effect() {
        let source = "<?php\nif ($this->load()) {\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_empty_elseif_followed_by_a_non_empty_one() {
        let source = "<?php\nif ($a) {\n    echo 1;\n} elseif ($b) {\n} elseif ($c) {\n    echo 3;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_empty_elseif_whose_literal_never_matches_a_later_one() {
        let source = "<?php\nif ($a) {\n    echo 1;\n} elseif ($value === 2) {\n} elseif ($value === 3 || null === $value) {\n    echo 3;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_empty_elseif_followed_by_a_non_empty_else() {
        let source = "<?php\nif ($a) {\n    echo 1;\n} elseif ($b) {\n} else {\n    echo 3;\n}";
        check(source, source);
    }

    #[test]
    fn folds_an_empty_if_into_its_single_elseif() {
        check(
            "<?php\nif ($a) {\n} elseif ($b) {\n    echo 2;\n}",
            "<?php\nif (!$a && $b) {\n    echo 2;\n}",
        );
    }

    #[test]
    fn parenthesizes_loose_operands_when_folding_into_an_elseif() {
        check(
            "<?php\nif ($a || $b) {\n} elseif ($c ?? $d) {\n    echo 2;\n}",
            "<?php\nif (!($a || $b) && ($c ?? $d)) {\n    echo 2;\n}",
        );
    }

    #[test]
    fn keeps_a_commented_empty_if_followed_by_an_elseif() {
        let source = "<?php\n// note\nif ($a) {\n} elseif ($b) {\n    echo 2;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_empty_if_followed_by_several_elseifs() {
        let source = "<?php\nif ($a) {\n} elseif ($b) {\n    echo 2;\n} elseif ($c) {\n    echo 3;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_empty_if_followed_by_an_elseif_and_an_else() {
        let source = "<?php\nif ($a) {\n} elseif ($b) {\n    echo 2;\n} else {\n    echo 3;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_empty_if_with_a_side_effect_followed_by_an_elseif() {
        let source = "<?php\nif ($this->load()) {\n} elseif ($b) {\n    echo 2;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_empty_branch_whose_condition_writes_a_variable() {
        for condition in [
            "!($first = $items[0])",
            "$a && ($b = $c)",
            "$a++",
            "--$this->count",
            "$items ??= []",
        ] {
            let source = &format!("<?php\nif ({condition}) {{\n}}");
            check(source, source);
            let source = &format!("<?php\nif ($value) {{\n    echo 1;\n}} elseif ({condition}) {{\n}}");
            check(source, source);
        }
    }

    #[test]
    fn negates_a_condition_writing_a_variable_another_branch_keeps() {
        check(
            "<?php\nif ($a && ($x = $b)) {\n} else {\n    echo 1;\n}",
            "<?php\nif (!($a && $x = $b)) {\n    echo 1;\n}",
        );
    }

    #[test]
    fn reprints_the_negated_condition_as_rector_does() {
        check(
            "<?php\nif(  $a  &&  ($x = $b) ){\n} else {\n    echo 1;\n}",
            "<?php\nif (!($a && $x = $b)) {\n    echo 1;\n}",
        );
    }

    #[test]
    fn folds_an_empty_if_whose_condition_changes_a_variable() {
        check(
            "<?php\nif ($a++) {\n} elseif ($b) {\n    echo 2;\n}",
            "<?php\nif (!$a++ && $b) {\n    echo 2;\n}",
        );
    }

    #[test]
    fn keeps_an_empty_if_assigning_its_condition_followed_by_an_elseif() {
        let source = "<?php\nif ($a = $c) {\n} elseif ($b) {\n    echo 2;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_empty_if_assigning_in_its_condition() {
        let source = "<?php\nif ($a && ($x = $b)) {\n}\nif ($x = $b) {\n} elseif ($c) {\n    echo 2;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_empty_if_with_a_comment() {
        let source = "<?php\nif ($a) {\n    // todo\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_empty_else_with_a_comment() {
        let source = "<?php\nif ($a) {\n    echo 1;\n} else {\n    // nothing\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_alternative_syntax_if() {
        let source = "<?php\nif ($a):\nendif;";
        check(source, source);
    }
}
