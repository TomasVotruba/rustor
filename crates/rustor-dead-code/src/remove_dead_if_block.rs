//! Removes `if`, `elseif` and `else` blocks that do nothing. An empty `else`
//! goes, then empty trailing `elseif` branches with a side-effect-free
//! condition, then an empty `if` with no other branch and a side-effect-free
//! condition. An empty `if` followed only by an `else` becomes the negated `if`
//! carrying the else body; one followed by a single `elseif` folds into
//! `if (!a && b)`. An empty `elseif` with a later branch goes only when no else
//! follows and the conditions are provably disjoint. Only brace-delimited
//! blocks without comments are touched.

use std::collections::HashSet;

use php_parser::ast::{
    Arena, ExprBinaryBooleanAnd, ExprBinaryEqual, ExprBinaryIdentical, ExprBinaryNotEqual, ExprBinaryNotIdentical,
    ExprBooleanNot, ExprBrackets, IntoNode, Node, StmtIf, Vec,
};
use php_parser::token::{Token, TokenId};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{comment_text, inspect_mut, leading_token, set_leading_trivia};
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
    *changed |= drop_empty_disjoint_else_ifs(if_node);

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
    let body_curly = open_curly_trivia(if_node.stmt.as_ref());
    let taken_else = if_node.r#else.take();
    *changed |= taken_else.is_some();
    let Some(Node::StmtElse(else_node)) = taken_else else {
        return false;
    };
    let Some(mut else_body) = else_node.stmt.take() else {
        return false;
    };
    set_open_curly_trivia(arena, &mut else_body, body_curly);
    if let Some(cond) = if_node.cond.take() {
        if_node.cond = Some(negate(arena, cond));
    }
    if_node.stmt = Some(else_body);
    false
}

fn statement_count(body: Option<&Node<'_>>) -> usize {
    match body {
        Some(Node::StmtStmtList(list)) => list.stmts.as_ref().map_or(0, |stmts| stmts.len()),
        _ => 1,
    }
}

fn open_curly_trivia<'a>(body: Option<&Node<'a>>) -> tokens::Trivia<'a> {
    match body {
        Some(Node::StmtStmtList(list)) => list.open_curly_bracket_tkn.and_then(|token| token.free_floating),
        _ => None,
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
    if else_if.colon_tkn.is_some() || !sideeffect::pure(if_node.cond.as_ref()) {
        return false;
    }
    if !matches!(else_if.stmt, Some(Node::StmtStmtList(_)))
        || has_comment(if_node.if_tkn)
        || if_node.stmt.as_ref().is_some_and(|body| !comment_text(body).is_empty())
        || has_comment(else_if.else_if_tkn)
    {
        return false;
    }
    let body_curly = open_curly_trivia(if_node.stmt.as_ref());
    let Some(Node::StmtElseIf(else_if)) = if_node.else_if.take().and_then(|else_ifs| else_ifs.into_iter().next())
    else {
        return true;
    };
    let (Some(else_if_cond), Some(mut else_if_body), Some(cond)) =
        (else_if.cond.take(), else_if.stmt.take(), if_node.cond.take())
    else {
        return true;
    };
    let mut right = wrap_for_and(arena, else_if_cond);
    set_leading_trivia(arena, &mut right, tokens::whitespace(arena, " "));
    set_open_curly_trivia(arena, &mut else_if_body, body_curly);
    if_node.cond = Some(
        ExprBinaryBooleanAnd {
            left: Some(wrap_for_and(arena, negate(arena, cond))),
            op_tkn: Some(tokens::with_trivia(
                arena,
                tokens::token(arena, TokenId::T_BOOLEAN_AND, "&&"),
                tokens::whitespace(arena, " "),
            )),
            right: Some(right),
            ..Default::default()
        }
        .node(arena),
    );
    if_node.stmt = Some(else_if_body);
    true
}

/// Parenthesizes an operand of `&&` unless it is known to bind tighter.
fn wrap_for_and<'a>(arena: &'a Arena, operand: Node<'a>) -> Node<'a> {
    if matches!(
        operand,
        Node::ExprBooleanNot(_)
            | Node::ExprBinaryBooleanAnd(_)
            | Node::ExprInstanceOf(_)
            | Node::ExprBinaryIdentical(_)
            | Node::ExprBinaryNotIdentical(_)
            | Node::ExprBinaryEqual(_)
            | Node::ExprBinaryNotEqual(_)
            | Node::ExprBinarySmaller(_)
            | Node::ExprBinarySmallerOrEqual(_)
            | Node::ExprBinaryGreater(_)
            | Node::ExprBinaryGreaterOrEqual(_)
    ) || binds_tighter_than_not(&operand)
    {
        return operand;
    }
    brackets(arena, operand)
}

fn brackets<'a>(arena: &'a Arena, expr: Node<'a>) -> Node<'a> {
    ExprBrackets {
        open_parenthesis_tkn: Some(tokens::char_token(arena, b'(')),
        expr: Some(expr),
        close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
        ..Default::default()
    }
    .node(arena)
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

/// Removes an empty elseif branch whose condition can never hold together
/// with any later branch's, reporting whether it removed any. An if with an else is left alone.
fn drop_empty_disjoint_else_ifs(if_node: &mut StmtIf<'_>) -> bool {
    if if_node.r#else.is_some() {
        return false;
    }
    let Some(else_ifs) = &mut if_node.else_if else {
        return false;
    };
    let mut changed = false;
    let mut index = 0;
    while index + 1 < else_ifs.len() {
        if is_disjoint_empty(&else_ifs[index], &else_ifs[index + 1..]) {
            else_ifs.remove(index);
            changed = true;
        } else {
            index += 1;
        }
    }
    changed
}

fn is_disjoint_empty(branch: &Node<'_>, later_branches: &[Node<'_>]) -> bool {
    let Node::StmtElseIf(else_if) = branch else {
        return false;
    };
    if !is_empty_block(else_if.stmt.as_ref()) || !comment_text(branch).is_empty() {
        return false;
    }
    let Some((variable, values)) = else_if.cond.as_ref().and_then(identical_literals) else {
        return false;
    };
    later_branches.iter().all(|later| {
        let Node::StmtElseIf(later) = later else {
            return false;
        };
        later
            .cond
            .as_ref()
            .and_then(identical_literals)
            .is_some_and(|(later_variable, later_values)| {
                later_variable == variable && values.is_disjoint(&later_values)
            })
    })
}

/// Reads `$var === literal`, or an `||` of such checks on one variable, giving
/// the variable name and the literals' spellings.
fn identical_literals(condition: &Node<'_>) -> Option<(String, HashSet<String>)> {
    match condition {
        Node::ExprBrackets(node) => identical_literals(node.expr.as_ref()?),
        Node::ExprBinaryBooleanOr(node) => {
            let (left_variable, mut left_values) = identical_literals(node.left.as_ref()?)?;
            let (right_variable, right_values) = identical_literals(node.right.as_ref()?)?;
            if left_variable != right_variable {
                return None;
            }
            left_values.extend(right_values);
            Some((left_variable, left_values))
        }
        Node::ExprBinaryIdentical(node) => {
            let (mut variable, mut value) = (node.left.as_ref()?, node.right.as_ref()?);
            if !matches!(variable, Node::ExprVariable(_)) {
                (variable, value) = (value, variable);
            }
            let name = plain_variable_name(variable)?;
            let spelling = literal_spelling(value)?;
            Some((name.to_string(), HashSet::from([spelling])))
        }
        _ => None,
    }
}

fn plain_variable_name<'a>(node: &Node<'a>) -> Option<&'a str> {
    let Node::ExprVariable(variable) = node else {
        return None;
    };
    match &variable.name {
        Some(Node::Identifier(identifier)) => Some(text(identifier.value)),
        _ => None,
    }
}

/// A canonical spelling of a true, false or null constant, or of a decimal
/// int literal without leading zeros or separators.
fn literal_spelling(node: &Node<'_>) -> Option<String> {
    match node {
        Node::ExprConstFetch(_) => ["true", "false", "null"]
            .into_iter()
            .find(|name| funccall::is_constant(node, name))
            .map(str::to_string),
        Node::ScalarLnumber(literal) => {
            let value = text(literal.value);
            if value.is_empty()
                || (value.len() > 1 && value.starts_with('0'))
                || !value.bytes().all(|byte| byte.is_ascii_digit())
            {
                return None;
            }
            Some(format!("int:{value}"))
        }
        _ => None,
    }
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

/// The logical negation of a condition: `!$a` loses its `!`, an operand that
/// binds tighter than `!` gets one prepended, anything else is wrapped in
/// parentheses first.
fn negate<'a>(arena: &'a Arena, condition: Node<'a>) -> Node<'a> {
    let condition = match condition {
        Node::ExprBooleanNot(boolean_not) => {
            let exclamation_trivia = boolean_not.exclamation_tkn.and_then(|token| token.free_floating);
            if let Some(mut inner) = boolean_not.expr.take() {
                if leading_token(&inner).is_some() {
                    set_leading_trivia(arena, &mut inner, exclamation_trivia);
                }
                return inner;
            }
            return Node::ExprBooleanNot(boolean_not);
        }
        other => other,
    };
    let condition = match invert_comparison(arena, condition) {
        Ok(inverted) => return inverted,
        Err(condition) => condition,
    };
    let mut condition = condition;
    let mut exclamation = tokens::char_token(arena, b'!');
    if let Some(leading) = leading_token(&condition) {
        exclamation = tokens::with_trivia(arena, exclamation, leading.free_floating);
        set_leading_trivia(arena, &mut condition, None);
    }
    if !binds_tighter_than_not(&condition) {
        condition = brackets(arena, condition);
    }
    ExprBooleanNot {
        exclamation_tkn: Some(exclamation),
        expr: Some(condition),
        ..Default::default()
    }
    .node(arena)
}

/// Flips `===` to `!==` and back, `==` to `!=` and back; gives the condition
/// back unchanged otherwise.
fn invert_comparison<'a>(arena: &'a Arena, condition: Node<'a>) -> Result<Node<'a>, Node<'a>> {
    let operator = |token: Option<&'a Token<'a>>, id: TokenId, value: &str| {
        Some(tokens::with_trivia(
            arena,
            tokens::token(arena, id, value),
            token.and_then(|token| token.free_floating),
        ))
    };
    Ok(match condition {
        Node::ExprBinaryIdentical(expr) => ExprBinaryNotIdentical {
            left: expr.left.take(),
            op_tkn: operator(expr.op_tkn, TokenId::T_IS_NOT_IDENTICAL, "!=="),
            right: expr.right.take(),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinaryNotIdentical(expr) => ExprBinaryIdentical {
            left: expr.left.take(),
            op_tkn: operator(expr.op_tkn, TokenId::T_IS_IDENTICAL, "==="),
            right: expr.right.take(),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinaryEqual(expr) => ExprBinaryNotEqual {
            left: expr.left.take(),
            op_tkn: operator(expr.op_tkn, TokenId::T_IS_NOT_EQUAL, "!="),
            right: expr.right.take(),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinaryNotEqual(expr) => ExprBinaryEqual {
            left: expr.left.take(),
            op_tkn: operator(expr.op_tkn, TokenId::T_IS_EQUAL, "=="),
            right: expr.right.take(),
            ..Default::default()
        }
        .node(arena),
        other => return Err(other),
    })
}

fn binds_tighter_than_not(node: &Node<'_>) -> bool {
    matches!(
        node,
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
            | Node::ExprIsset(_)
            | Node::ExprEmpty(_)
            | Node::ExprBrackets(_)
    )
}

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
    fn drops_an_empty_elseif_whose_literal_never_matches_a_later_one() {
        check(
            "<?php\nif ($a) {\n    echo 1;\n} elseif ($value === 2) {\n} elseif ($value === 3 || null === $value) {\n    echo 3;\n}",
            "<?php\nif ($a) {\n    echo 1;\n} elseif ($value === 3 || null === $value) {\n    echo 3;\n}",
        );
    }

    #[test]
    fn keeps_an_empty_elseif_whose_literal_a_later_one_also_checks() {
        let source = "<?php\nif ($a) {\n    echo 1;\n} elseif ($value === 2) {\n} elseif ($value === 3 || $value === 2) {\n    echo 3;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_empty_elseif_checking_another_variable_than_a_later_one() {
        let source =
            "<?php\nif ($a) {\n    echo 1;\n} elseif ($value === 2) {\n} elseif ($other === 3) {\n    echo 3;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_empty_elseif_compared_loosely_or_to_a_non_canonical_literal() {
        let source = "<?php\nif ($a) {\n    echo 1;\n} elseif ($value == 2) {\n} elseif ($value === 010) {\n} elseif ($value === 8) {\n    echo 3;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_empty_disjoint_elseif_followed_by_an_else() {
        let source = "<?php\nif ($a) {\n    echo 1;\n} elseif ($value === 2) {\n} elseif ($value === 3) {\n    echo 3;\n} else {\n    echo 4;\n}";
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
