//! Folds an `if` that returns one bool literal, followed by a return of the other, into a single return of
//! the condition: `if ($a === $b) { return true; } return false;` becomes `return $a === $b;`. A condition
//! that is not a bool from its syntax alone is cast with `(bool)`, so the returned value stays the same. The
//! leading comments of the if and of both returns move above the folded return; a pair with a comment
//! anywhere else is left alone.

use php_parser::ast::{Arena, Node, Vec};
use php_parser::token::{Token, TokenId};
use php_parser::visitor::leading::leading_token_mut;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::{
    comment_text, indentation, inspect_mut, leading_token, reindent, set_leading_trivia, token_comments, token_text,
};
use rustor_base::rule::internal::tokens::{self, Trivia};
use rustor_base::rule::internal::{blankline, boolexpr, precedence};

/// Folds an if-return-bool pair into a direct return of the condition.
#[derive(Default)]
pub struct SimplifyIfReturnBool;

impl Rule for SimplifyIfReturnBool {
    fn name(&self) -> &'static str {
        "simplify-if-return-bool"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let statements = match node {
                Node::Root(typed) => &mut typed.stmts,
                Node::StmtStmtList(typed) => &mut typed.stmts,
                Node::StmtFunction(typed) => &mut typed.stmts,
                Node::ExprClosure(typed) => &mut typed.stmts,
                Node::StmtNamespace(typed) => &mut typed.stmts,
                Node::StmtCase(typed) => &mut typed.stmts,
                Node::StmtDefault(typed) => &mut typed.stmts,
                _ => return true,
            };
            if let Some(statements) = statements {
                changed |= fold(arena, statements);
            }
            true
        });
        changed
    }
}

/// How the condition becomes the returned value.
#[derive(Clone, Copy)]
enum Replacement {
    Cast,
    Negate,
}

/// Replaces each eligible if + return pair of one block with the single return it folds to, reporting
/// whether any was.
fn fold<'a>(arena: &'a Arena, statements: &mut Vec<'a, Node<'a>>) -> bool {
    let mut changed = false;
    let mut index = 0;
    while index + 1 < statements.len() {
        let (head, tail) = statements.split_at_mut(index + 1);
        if fold_pair(arena, &mut head[index], &mut tail[0]) {
            join_like_insertion(arena, statements, index);
            statements.remove(index);
            changed = true;
        }
        index += 1;
    }
    changed
}

/// Spaces the folded return the way php-parser prints a list where two statements turned into a new one: it
/// is inserted on the next line after the statement before, or, when the pair opened the list, it keeps the
/// gap ahead of the if and the statement after it loses its own.
fn join_like_insertion<'a>(arena: &'a Arena, statements: &mut [Node<'a>], index: usize) {
    if index == 0 && index + 2 < statements.len() {
        blankline::collapse_before(arena, &mut statements[index + 2]);
        return;
    }
    blankline::collapse_before(arena, &mut statements[index + 1]);
}

/// Rewrites the return that follows an if into the folded return, reporting whether it did; the caller then
/// drops the if.
fn fold_pair<'a>(arena: &'a Arena, statement: &mut Node<'a>, next: &mut Node<'a>) -> bool {
    let Some(replacement) = plan(statement, next) else {
        return false;
    };
    let if_indent = indentation(statement);
    let (Node::StmtIf(if_stmt), Node::StmtReturn(next_return)) = (statement, next) else {
        return false;
    };
    let if_tkn = if_stmt.if_tkn;
    let Some(cond) = if_stmt.cond.take() else {
        return false;
    };
    let Some(inner) = single_return_mut(if_stmt.stmt.as_mut()) else {
        return false;
    };
    if !token_comments(return_token(inner)).is_empty() {
        let inner_indent = indentation(inner);
        reindent(arena, inner, &inner_indent, &if_indent);
    }
    let inner_return_tkn = return_token(inner);

    let value_trivia = next_return
        .expr
        .as_ref()
        .and_then(leading_token)
        .and_then(|leading| leading.free_floating);
    let mut value = match replacement {
        Replacement::Cast => boolexpr::cast(arena, cond),
        Replacement::Negate => boolexpr::negate(arena, without_redundant_operand_brackets(arena, cond)),
    };
    reprint_operand(arena, &mut value);
    set_leading_trivia(arena, &mut value, value_trivia);
    next_return.expr = Some(value);
    let merged = merged_trivia(arena, if_tkn, &[inner_return_tkn, next_return.return_tkn]);
    next_return.return_tkn = next_return
        .return_tkn
        .map(|token| tokens::with_trivia(arena, token, merged));
    true
}

/// Decides whether the pair folds, and how.
fn plan(statement: &Node<'_>, next: &Node<'_>) -> Option<Replacement> {
    let Node::StmtIf(if_stmt) = statement else {
        return None;
    };
    if if_stmt.colon_tkn.is_some()
        || if_stmt.else_if.as_deref().is_some_and(|else_ifs| !else_ifs.is_empty())
        || if_stmt.r#else.is_some()
    {
        return None;
    }
    let Node::StmtReturn(next_return) = next else {
        return None;
    };
    let next_expr = next_return.expr.as_ref()?;
    if next_return.return_tkn.is_none() || if_stmt.if_tkn.is_none() {
        return None;
    }
    let inner = single_return(if_stmt.stmt.as_ref()?)?;
    let Node::StmtReturn(inner_return) = inner else {
        return None;
    };
    let inner_expr = inner_return.expr.as_ref()?;
    let cond = if_stmt.cond.as_ref()?;

    let replacement = if boolexpr::is_true(inner_expr) && boolexpr::is_false(next_expr) {
        Replacement::Cast
    } else if boolexpr::is_false(inner_expr) && boolexpr::is_true(next_expr) {
        // like Rector, keep a condition with a nested negative comparison rather than wrap it in a double
        // negation
        if !is_negative_comparison(cond) && token_text(cond).contains("!=") {
            return None;
        }
        Replacement::Negate
    } else {
        return None;
    };

    // the leading comments of the if, of the inner return and of the next return move above the folded
    // return; a comment anywhere else would be lost
    let inner_comments = token_comments(inner_return.return_tkn);
    if comment_text(statement) != token_comments(if_stmt.if_tkn) + &inner_comments
        || comment_text(next) != token_comments(next_return.return_tkn)
    {
        return None;
    }
    leading_token(next_expr)?;
    Some(replacement)
}

/// Drops the parentheses around an operand of a `||` or `&&` that binds tighter anyway, as Rector does once
/// the condition is wrapped in a negation: `($a === 1) || ($b === 2)` reads `$a === 1 || $b === 2`.
fn without_redundant_operand_brackets<'a>(arena: &'a Arena, mut cond: Node<'a>) -> Node<'a> {
    let level = precedence::level(&cond);
    let (left, right) = match &mut cond {
        Node::ExprBinaryBooleanOr(binary) => (&mut binary.left, &mut binary.right),
        Node::ExprBinaryBooleanAnd(binary) => (&mut binary.left, &mut binary.right),
        _ => return cond,
    };
    for operand in [left, right] {
        let Some(Node::ExprBrackets(brackets)) = operand else {
            continue;
        };
        let Some(inner) = brackets.expr.as_ref() else {
            continue;
        };
        if !precedence::binds_tighter(inner, level)
            || has_comment(brackets.open_parenthesis_tkn)
            || has_comment(brackets.close_parenthesis_tkn)
        {
            continue;
        }
        let open_parenthesis = brackets.open_parenthesis_tkn;
        let Some(mut inner) = brackets.expr.take() else {
            continue;
        };
        if let Some(open_parenthesis) = open_parenthesis
            && leading_token(&inner).is_some()
        {
            set_leading_trivia(arena, &mut inner, open_parenthesis.free_floating);
        }
        *operand = Some(inner);
    }
    cond
}

/// Respaces a binary operation put under a new `!` or `(bool)`: Rector prints such an operand afresh, one
/// space around each operator, down through the binary operations nested in it.
fn reprint_operand<'a>(arena: &'a Arena, value: &mut Node<'a>) {
    let operand = match value {
        Node::ExprBooleanNot(prefix) => &mut prefix.expr,
        Node::ExprCastBool(prefix) => &mut prefix.expr,
        _ => return,
    };
    let Some(mut operand) = operand.as_mut() else {
        return;
    };
    if let Node::ExprBrackets(brackets) = operand {
        let Some(inner) = brackets.expr.as_mut() else {
            return;
        };
        operand = inner;
    }
    respace_binary(arena, operand);
}

macro_rules! binary_parts {
    ($node:expr, [$($kind:ident),*]) => {
        match $node {
            $(Node::$kind(binary) => Some((&mut binary.left, &mut binary.op_tkn, &mut binary.right)),)*
            _ => None,
        }
    };
}

/// The operands and operator of a binary operation.
#[allow(clippy::type_complexity)]
fn binary_parts<'t, 'a>(
    node: &'t mut Node<'a>,
) -> Option<(
    &'t mut Option<Node<'a>>,
    &'t mut Option<&'a Token<'a>>,
    &'t mut Option<Node<'a>>,
)> {
    binary_parts!(
        node,
        [
            ExprBinaryBitwiseAnd,
            ExprBinaryBitwiseOr,
            ExprBinaryBitwiseXor,
            ExprBinaryBooleanAnd,
            ExprBinaryBooleanOr,
            ExprBinaryCoalesce,
            ExprBinaryPipe,
            ExprBinaryConcat,
            ExprBinaryDiv,
            ExprBinaryEqual,
            ExprBinaryGreater,
            ExprBinaryGreaterOrEqual,
            ExprBinaryIdentical,
            ExprBinaryLogicalAnd,
            ExprBinaryLogicalOr,
            ExprBinaryLogicalXor,
            ExprBinaryMinus,
            ExprBinaryMod,
            ExprBinaryMul,
            ExprBinaryNotEqual,
            ExprBinaryNotIdentical,
            ExprBinaryPlus,
            ExprBinaryPow,
            ExprBinaryShiftLeft,
            ExprBinaryShiftRight,
            ExprBinarySmaller,
            ExprBinarySmallerOrEqual,
            ExprBinarySpaceship
        ]
    )
}

fn respace_binary<'a>(arena: &'a Arena, node: &mut Node<'a>) {
    let Some((left, operator, right)) = binary_parts(node) else {
        return;
    };
    let Some(operator_token) = *operator else {
        return;
    };
    let Some(right_node) = right.as_mut() else {
        return;
    };
    let Some(right_leading) = leading_token_mut(right_node) else {
        return;
    };
    if has_comment(Some(operator_token)) || has_comment(Some(*right_leading)) {
        return;
    }
    *operator = Some(tokens::with_trivia(
        arena,
        operator_token,
        tokens::whitespace(arena, " "),
    ));
    *right_leading = tokens::with_trivia(arena, right_leading, tokens::whitespace(arena, " "));
    if let Some(left) = left.as_mut() {
        respace_binary(arena, left);
    }
    respace_binary(arena, right_node);
}

fn has_comment(carrier: Option<&Token<'_>>) -> bool {
    !token_comments(carrier).is_empty()
}

/// The leading trivia of the folded return: the if's, followed by the comments of the inner and then the next
/// return when they have any. The whitespace ahead of each return's first comment is dropped, since the
/// trivia before it already ends with the indentation that comment takes.
fn merged_trivia<'a>(
    arena: &'a Arena,
    if_token: Option<&'a Token<'a>>,
    return_tokens: &[Option<&'a Token<'a>>],
) -> Trivia<'a> {
    let if_trivia = if_token.and_then(|token| token.free_floating);
    let mut merged: std::vec::Vec<Token<'a>> = if_trivia.unwrap_or_default().to_vec();
    let mut changed = false;
    for &return_token in return_tokens {
        if token_comments(return_token).is_empty() {
            continue;
        }
        let mut return_trivia = return_token.and_then(|token| token.free_floating).unwrap_or_default();
        while let Some((first, rest)) = return_trivia.split_first()
            && first.id == TokenId::T_WHITESPACE
        {
            return_trivia = rest;
        }
        merged.extend_from_slice(return_trivia);
        changed = true;
    }
    if !changed {
        return if_trivia;
    }
    let merged: &'a [Token<'a>] = arena.alloc_slice_copy(&merged);
    Some(merged)
}

/// The only statement of an if body when it is a return of a value, braced or not.
fn single_return<'t, 'a>(body: &'t Node<'a>) -> Option<&'t Node<'a>> {
    let body = match body {
        Node::StmtStmtList(list) => match list.stmts.as_deref() {
            Some([single]) => single,
            _ => return None,
        },
        _ => body,
    };
    matches!(body, Node::StmtReturn(inner) if inner.expr.is_some()).then_some(body)
}

fn single_return_mut<'t, 'a>(body: Option<&'t mut Node<'a>>) -> Option<&'t mut Node<'a>> {
    match body? {
        Node::StmtStmtList(list) => list.stmts.as_mut()?.first_mut(),
        body => Some(body),
    }
}

fn return_token<'a>(statement: &Node<'a>) -> Option<&'a Token<'a>> {
    match statement {
        Node::StmtReturn(return_stmt) => return_stmt.return_tkn,
        _ => None,
    }
}

fn is_negative_comparison(cond: &Node<'_>) -> bool {
    matches!(cond, Node::ExprBinaryNotIdentical(_) | Node::ExprBinaryNotEqual(_))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&SimplifyIfReturnBool, source, expected);
    }

    #[test]
    fn returns_a_comparison_condition() {
        check(
            "<?php\nfunction run($a)\n{\n    if (strpos($a, \"\\n\") === false) {\n        return true;\n    }\n\n    return false;\n}",
            "<?php\nfunction run($a)\n{\n    return strpos($a, \"\\n\") === false;\n}",
        );
    }

    #[test]
    fn joins_the_folded_return_to_the_statement_before_on_the_next_line() {
        check(
            "<?php\nfunction run($a)\n{\n    echo 1;\n\n    if ($a === 1) {\n        return true;\n    }\n\n    return false;\n}",
            "<?php\nfunction run($a)\n{\n    echo 1;\n    return $a === 1;\n}",
        );
    }

    #[test]
    fn prints_a_negated_condition_on_one_line() {
        check(
            "<?php\nfunction run($a, $b)\n{\n    if ($a->one() ||\n        $b->two()) {\n        return false;\n    }\n    return true;\n}",
            "<?php\nfunction run($a, $b)\n{\n    return !($a->one() || $b->two());\n}",
        );
    }

    #[test]
    fn inverts_a_comparison_condition() {
        check(
            "<?php\nfunction run($a)\n{\n    if ($a === null) {\n        return false;\n    }\n    return true;\n}",
            "<?php\nfunction run($a)\n{\n    return $a !== null;\n}",
        );
    }

    #[test]
    fn inverts_a_negative_comparison_condition() {
        check(
            "<?php\nfunction run($a)\n{\n    if ($a != 5) {\n        return false;\n    }\n    return true;\n}",
            "<?php\nfunction run($a)\n{\n    return $a == 5;\n}",
        );
    }

    #[test]
    fn casts_a_non_bool_condition() {
        check(
            "<?php\nfunction run($a)\n{\n    if ($a->getValue()) {\n        return true;\n    }\n    return false;\n}",
            "<?php\nfunction run($a)\n{\n    return (bool) $a->getValue();\n}",
        );
    }

    #[test]
    fn negates_a_non_bool_condition() {
        check(
            "<?php\nfunction run($a)\n{\n    if ($a) {\n        return false;\n    }\n    return true;\n}",
            "<?php\nfunction run($a)\n{\n    return !$a;\n}",
        );
    }

    #[test]
    fn drops_redundant_operand_parentheses_of_a_negated_or() {
        check(
            "<?php\nfunction run($a, $b)\n{\n    if (($a === true) || ($b === true)) {\n        return false;\n    }\n    return true;\n}",
            "<?php\nfunction run($a, $b)\n{\n    return !($a === true || $b === true);\n}",
        );
    }

    #[test]
    fn keeps_operand_parentheses_a_negated_and_needs() {
        check(
            "<?php\nfunction run($a, $b, $c)\n{\n    if (($a || $b) && $c) {\n        return false;\n    }\n    return true;\n}",
            "<?php\nfunction run($a, $b, $c)\n{\n    return !(($a || $b) && $c);\n}",
        );
    }

    #[test]
    fn drops_the_negation_of_a_negated_condition() {
        check(
            "<?php\nfunction run($a)\n{\n    if (!is_array($a)) {\n        return false;\n    }\n    return true;\n}",
            "<?php\nfunction run($a)\n{\n    return is_array($a);\n}",
        );
    }

    #[test]
    fn folds_a_braceless_if_inside_a_method() {
        check(
            "<?php\nclass SomeClass\n{\n    public function run($a, $b)\n    {\n        if ($a && $b) return true;\n        return false;\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function run($a, $b)\n    {\n        return $a && $b;\n    }\n}",
        );
    }

    #[test]
    fn keeps_the_leading_comment_of_the_if() {
        check(
            "<?php\nfunction run($a)\n{\n    // only arrays\n    if (is_array($a)) {\n        return true;\n    }\n    return false;\n}",
            "<?php\nfunction run($a)\n{\n    // only arrays\n    return is_array($a);\n}",
        );
    }

    #[test]
    fn keeps_the_leading_comment_of_the_return() {
        check(
            "<?php\nfunction run($a)\n{\n    if (!is_string($a)) {\n        return false;\n    }\n\n    // a very important comment\n    return true;\n}",
            "<?php\nfunction run($a)\n{\n    // a very important comment\n    return is_string($a);\n}",
        );
    }

    #[test]
    fn keeps_the_leading_comments_of_both_the_if_and_the_return() {
        check(
            "<?php\nfunction run($a)\n{\n    // first\n    if (!is_string($a)) {\n        return false;\n    }\n\n    /**\n     * second\n     */\n    return true;\n}",
            "<?php\nfunction run($a)\n{\n    // first\n    /**\n     * second\n     */\n    return is_string($a);\n}",
        );
    }

    #[test]
    fn keeps_a_condition_with_a_nested_negative_comparison_returning_false() {
        check(
            "<?php\nfunction run($a, $b)\n{\n    if ($a !== null && $b) {\n        return false;\n    }\n    return true;\n}",
            "<?php\nfunction run($a, $b)\n{\n    if ($a !== null && $b) {\n        return false;\n    }\n    return true;\n}",
        );
    }

    #[test]
    fn keeps_an_if_returning_the_same_literal_as_the_next_return() {
        check(
            "<?php\nfunction run($a)\n{\n    if ($a) {\n        return true;\n    }\n    return true;\n}",
            "<?php\nfunction run($a)\n{\n    if ($a) {\n        return true;\n    }\n    return true;\n}",
        );
    }

    #[test]
    fn keeps_an_if_followed_by_a_non_literal_return() {
        check(
            "<?php\nfunction run($a)\n{\n    if ($a) {\n        return true;\n    }\n    return $a > 1;\n}",
            "<?php\nfunction run($a)\n{\n    if ($a) {\n        return true;\n    }\n    return $a > 1;\n}",
        );
    }

    #[test]
    fn keeps_an_if_with_an_else() {
        check(
            "<?php\nfunction run($a)\n{\n    if ($a) {\n        return true;\n    } else {\n        $a = 1;\n    }\n    return false;\n}",
            "<?php\nfunction run($a)\n{\n    if ($a) {\n        return true;\n    } else {\n        $a = 1;\n    }\n    return false;\n}",
        );
    }

    #[test]
    fn keeps_an_if_with_more_statements() {
        check(
            "<?php\nfunction run($a)\n{\n    if ($a) {\n        echo 1;\n        return true;\n    }\n    return false;\n}",
            "<?php\nfunction run($a)\n{\n    if ($a) {\n        echo 1;\n        return true;\n    }\n    return false;\n}",
        );
    }

    #[test]
    fn moves_the_comment_of_the_inner_return_above_the_folded_return() {
        check(
            "<?php\nfunction run($a)\n{\n    if ($a) {\n        // found\n        // twice\n        return true;\n    }\n\n    // fallback\n    return false;\n}",
            "<?php\nfunction run($a)\n{\n    // found\n    // twice\n    // fallback\n    return (bool) $a;\n}",
        );
    }

    #[test]
    fn keeps_a_pair_whose_if_body_ends_with_a_comment() {
        check(
            "<?php\nfunction run($a)\n{\n    if ($a) {\n        return true;\n        // found\n    }\n    return false;\n}",
            "<?php\nfunction run($a)\n{\n    if ($a) {\n        return true;\n        // found\n    }\n    return false;\n}",
        );
    }
}
