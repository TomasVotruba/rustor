//! Folds an `if` that returns one bool literal, followed by a return of the other, into a single return of
//! the condition: `if ($a === $b) { return true; } return false;` becomes `return $a === $b;`. A condition
//! that is not a bool is cast with `(bool)`, so the returned value stays the same; one that holds an object or
//! null is compared with `!== null`. The
//! leading comments of the if and of both returns move above the folded return; a pair with a comment
//! anywhere else is left alone, and so is an `&&` or `||` condition that would have to be negated. A negated
//! `$a < $b` of two ints becomes `$a >= $b`; any other ordering is left alone, as the two differ for NAN.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Arena, Node, Vec};
use php_parser::token::{Token, TokenId};

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::flow::{Atom, Type};
use rustor_base::rule::internal::nodeutil::node_id;
use rustor_base::rule::internal::nodewalk::{
    bracketed, comment_text, indentation, inspect, inspect_mut, leading_token, reindent, set_leading_trivia,
    token_comments, token_text,
};
use rustor_base::rule::internal::tokens::{self, Trivia};
use rustor_base::rule::internal::{blankline, boolexpr, demorgan, snippet};

/// Folds an if-return-bool pair into a direct return of the condition.
#[derive(Default)]
pub struct SimplifyIfReturnBool {
    signatures: Option<Arc<Collector>>,
}

impl SimplifyIfReturnBool {
    pub fn new() -> Self {
        Self::default()
    }

    /// Also types the calls of functions and methods of other scanned files.
    pub fn with_collector(signatures: Arc<Collector>) -> Self {
        SimplifyIfReturnBool {
            signatures: Some(signatures),
        }
    }

    /// The conditions of the ifs returning a bool literal whose type needs no cast, by id.
    fn typed_conditions(&self, root: &Node<'_>, context: &FileContext<'_>) -> HashMap<usize, Proof> {
        let mut conditions = std::vec::Vec::new();
        inspect(root, &mut |node| {
            if let Node::StmtIf(if_stmt) = node
                && let Some(Node::StmtReturn(inner)) = if_stmt.stmt.as_ref().and_then(single_return)
                && inner
                    .expr
                    .as_ref()
                    .is_some_and(|expr| boolexpr::is_true(expr) || boolexpr::is_false(expr))
                && let Some(condition) = &if_stmt.cond
            {
                conditions.push(negated(condition).unwrap_or(condition));
            }
            true
        });
        conditions.retain(|condition| !boolexpr::is_bool(condition));
        if conditions.is_empty() {
            return HashMap::new();
        }
        let types = context.types(root, self.signatures.as_deref());
        conditions
            .into_iter()
            .filter_map(|condition| Some((node_id(condition), Proof::of(types.get_defined(condition)?)?)))
            .collect()
    }
}

impl Rule for SimplifyIfReturnBool {
    fn name(&self) -> &'static str {
        "simplify-if-return-bool"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let proofs = Proofs {
            conditions: self.typed_conditions(root, context),
            int_orderings: demorgan::int_orderings(root, context),
        };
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
                changed |= fold(arena, statements, &proofs);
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

/// What is proven of the conditions of a file, by id.
struct Proofs {
    conditions: HashMap<usize, Proof>,
    int_orderings: HashSet<usize>,
}

/// What the type of a condition proves.
#[derive(Clone, Copy)]
enum Proof {
    Bool,
    /// An object or null, so it is truthy whenever it is not null.
    NullableObject,
}

impl Proof {
    fn of(known: &Type) -> Option<Proof> {
        if known.is_bool() {
            return Some(Proof::Bool);
        }
        let object = known.without_null();
        let is_truthy = object.is_object() && !object.atoms().iter().any(is_falsy_object);
        (is_truthy && known.atoms().contains(&Atom::Null)).then_some(Proof::NullableObject)
    }
}

/// Whether the class casts to false for some values, unlike any other object.
fn is_falsy_object(atom: &Atom) -> bool {
    const CLASSES: [&str; 4] = ["SimpleXMLElement", "SimpleXMLIterator", "GMP", "BcMath\\Number"];
    matches!(atom, Atom::Class(name) if CLASSES.iter().any(|class| name.eq_ignore_ascii_case(class)))
}

/// The expression under a `!`.
fn negated<'t, 'a>(condition: &'t Node<'a>) -> Option<&'t Node<'a>> {
    match condition {
        Node::ExprBooleanNot(not) => not.expr.as_ref(),
        _ => None,
    }
}

/// The condition as a bool: itself, `$condition !== null` or `(bool) $condition`, by what its type proves.
fn as_bool<'a>(arena: &'a Arena, mut condition: Node<'a>, proofs: &Proofs, if_indent: &str) -> Node<'a> {
    match proofs.conditions.get(&node_id(&condition)) {
        Some(Proof::Bool) => condition,
        Some(Proof::NullableObject) => match snippet::parse_expression(arena, "$condition !== null") {
            Some(Node::ExprBinaryNotIdentical(comparison)) => {
                comparison.left = Some(if boolexpr::is_atomic(&condition) {
                    condition
                } else {
                    bracketed(arena, condition)
                });
                Node::ExprBinaryNotIdentical(comparison)
            }
            _ => boolexpr::cast(arena, condition),
        },
        None => {
            // php-parser prints a pipe it puts in new brackets on a line of its own
            if !boolexpr::is_bool(&condition)
                && let Node::ExprBinaryPipe(pipe) = &mut condition
                && let Some(operator) = pipe.op_tkn
            {
                let trivia = tokens::whitespace(arena, &format!("\n{if_indent}    "));
                pipe.op_tkn = Some(tokens::with_trivia(arena, operator, trivia));
            }
            boolexpr::cast(arena, condition)
        }
    }
}

/// Replaces each eligible if + return pair of one block with the single return it folds to, reporting
/// whether any was.
fn fold<'a>(arena: &'a Arena, statements: &mut Vec<'a, Node<'a>>, proofs: &Proofs) -> bool {
    let mut changed = false;
    let mut index = 0;
    while index + 1 < statements.len() {
        let (head, tail) = statements.split_at_mut(index + 1);
        if fold_pair(arena, &mut head[index], &mut tail[0], proofs) {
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
fn fold_pair<'a>(arena: &'a Arena, statement: &mut Node<'a>, next: &mut Node<'a>, proofs: &Proofs) -> bool {
    let Some(replacement) = plan(statement, next, proofs) else {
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
        Replacement::Cast => as_bool(arena, cond, proofs, &if_indent),
        Replacement::Negate => match cond {
            Node::ExprBooleanNot(not)
                if not
                    .expr
                    .as_ref()
                    .is_some_and(|expr| proofs.conditions.contains_key(&node_id(expr))) =>
            {
                let Some(expr) = not.expr.take() else {
                    return false;
                };
                as_bool(arena, expr, proofs, &if_indent)
            }
            cond if is_ordering(&cond) => demorgan::invert_int_ordering(arena, cond),
            cond => boolexpr::negate(arena, cond),
        },
    };
    set_leading_trivia(arena, &mut value, value_trivia);
    next_return.expr = Some(value);
    let merged = merged_trivia(arena, if_tkn, &[inner_return_tkn, next_return.return_tkn]);
    next_return.return_tkn = next_return
        .return_tkn
        .map(|token| tokens::with_trivia(arena, token, merged));
    true
}

fn is_ordering(condition: &Node<'_>) -> bool {
    matches!(
        condition,
        Node::ExprBinarySmaller(_)
            | Node::ExprBinarySmallerOrEqual(_)
            | Node::ExprBinaryGreater(_)
            | Node::ExprBinaryGreaterOrEqual(_)
    )
}

/// Decides whether the pair folds, and how.
fn plan(statement: &Node<'_>, next: &Node<'_>, proofs: &Proofs) -> Option<Replacement> {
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
        // a negated `&&` or `||` is harder to read than the early return
        if is_and_or(cond) {
            return None;
        }
        // so is a negated ordering, unless its operator can be flipped
        if is_ordering(cond) && !proofs.int_orderings.contains(&node_id(cond)) {
            return None;
        }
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

fn is_and_or(cond: &Node<'_>) -> bool {
    match cond {
        Node::ExprBrackets(brackets) => brackets.expr.as_ref().is_some_and(is_and_or),
        _ => matches!(cond, Node::ExprBinaryBooleanAnd(_) | Node::ExprBinaryBooleanOr(_)),
    }
}

fn is_negative_comparison(cond: &Node<'_>) -> bool {
    matches!(cond, Node::ExprBinaryNotIdentical(_) | Node::ExprBinaryNotEqual(_))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{assert_rule, with_root};

    fn check(source: &str, expected: &str) {
        assert_rule(&SimplifyIfReturnBool::new(), source, expected);
    }

    #[test]
    fn breaks_a_pipe_it_casts() {
        check(
            "<?php\nfunction run($value)\n{\n    if ($value |> other(...)) {\n        return true;\n    }\n    return false;\n}",
            "<?php\nfunction run($value)\n{\n    return (bool) ($value\n        |> other(...));\n}",
        );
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
    fn keeps_a_multiline_or_returning_false() {
        check(
            "<?php\nfunction run($a, $b)\n{\n    if ($a->one() ||\n        $b->two()) {\n        return false;\n    }\n    return true;\n}",
            "<?php\nfunction run($a, $b)\n{\n    if ($a->one() ||\n        $b->two()) {\n        return false;\n    }\n    return true;\n}",
        );
    }

    #[test]
    fn keeps_a_multiline_and_returning_false() {
        check(
            "<?php\nclass Filter\n{\n    public function allow(): bool\n    {\n        if ($this->query instanceof Query\n            && $this->query->container instanceof User\n            && !$this->query->container->is($this->query->user)) {\n            // Don't display from another user\n            return false;\n        }\n\n        return true;\n    }\n}",
            "<?php\nclass Filter\n{\n    public function allow(): bool\n    {\n        if ($this->query instanceof Query\n            && $this->query->container instanceof User\n            && !$this->query->container->is($this->query->user)) {\n            // Don't display from another user\n            return false;\n        }\n\n        return true;\n    }\n}",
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
    fn keeps_an_or_returning_false() {
        check(
            "<?php\nfunction run($a, $b)\n{\n    if (($a === true) || ($b === true)) {\n        return false;\n    }\n    return true;\n}",
            "<?php\nfunction run($a, $b)\n{\n    if (($a === true) || ($b === true)) {\n        return false;\n    }\n    return true;\n}",
        );
    }

    #[test]
    fn keeps_an_and_returning_false() {
        check(
            "<?php\nfunction run($a, $b, $c)\n{\n    if (($a || $b) && $c) {\n        return false;\n    }\n    return true;\n}",
            "<?php\nfunction run($a, $b, $c)\n{\n    if (($a || $b) && $c) {\n        return false;\n    }\n    return true;\n}",
        );
    }

    #[test]
    fn keeps_a_nested_and_or_returning_false() {
        check(
            "<?php\nfunction run($value)\n{\n    if (is_string($value) && (trim($value) === '' || $value === 'null')) {\n        return false;\n    }\n\n    return true;\n}",
            "<?php\nfunction run($value)\n{\n    if (is_string($value) && (trim($value) === '' || $value === 'null')) {\n        return false;\n    }\n\n    return true;\n}",
        );
    }

    #[test]
    fn keeps_a_bracketed_or_returning_false() {
        check(
            "<?php\nfunction run($a, $b)\n{\n    if (($a || $b)) {\n        return false;\n    }\n    return true;\n}",
            "<?php\nfunction run($a, $b)\n{\n    if (($a || $b)) {\n        return false;\n    }\n    return true;\n}",
        );
    }

    #[test]
    fn returns_an_or_condition_directly() {
        check(
            "<?php\nfunction run($a, $b)\n{\n    if (($a === true) || ($b === true)) {\n        return true;\n    }\n\n    return false;\n}",
            "<?php\nfunction run($a, $b)\n{\n    return ($a === true) || ($b === true);\n}",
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

    /// Folds `if (condition) { return ...; }` in a method, for each returned literal, condition and result.
    fn check_typed(cases: &[(&str, &str, &str)]) {
        for (returned, condition, expected) in cases {
            let other = if *returned == "true" { "false" } else { "true" };
            let method = |body: &str| {
                format!(
                    "<?php\nclass Some\n{{\n    public function run(?\\DateTime $a, ?\\DateTime $b, bool $c, ?\\SimpleXMLElement $d, ?string $e, \\DateTime|string|null $f)\n    {{\n{body}\n    }}\n\n    private function isValid(): bool\n    {{\n        return true;\n    }}\n}}"
                )
            };
            let source = method(&format!(
                "        if ({condition}) {{\n            return {returned};\n        }}\n\n        return {other};"
            ));
            let mut signatures = Collector::new();
            with_root(&source, |_, root| signatures.collect(root));
            assert_rule(
                &SimplifyIfReturnBool::with_collector(Arc::new(signatures)),
                &source,
                &method(&format!("        return {expected};")),
            );
        }
    }

    #[test]
    fn compares_a_nullable_object_with_null() {
        check_typed(&[
            ("true", "$a", "$a !== null"),
            ("true", "$c ? $a : $b", "($c ? $a : $b) !== null"),
            ("false", "!$a", "$a !== null"),
            ("false", "$a", "!$a"),
        ]);
    }

    #[test]
    fn returns_a_condition_typed_bool() {
        check_typed(&[
            ("true", "$c", "$c"),
            ("false", "!$c", "$c"),
            ("true", "$this->isValid()", "$this->isValid()"),
        ]);
    }

    #[test]
    fn casts_a_value_falsy_besides_null() {
        check_typed(&[
            ("true", "$d", "(bool) $d"),
            ("true", "$e", "(bool) $e"),
            ("true", "$f", "(bool) $f"),
        ]);
    }

    /// Kunena/Kunena-Forum: ToolsRepairTrait::checkTimeout() became `return !($time - $start < 14);`.
    #[test]
    fn flips_a_negated_ordering_of_two_ints_only() {
        let run = |types: &str, body: &str| format!("<?php\nfunction run({types})\n{{\n{body}\n}}");
        let folded =
            |condition: &str| format!("    if ({condition}) {{\n        return false;\n    }}\n\n    return true;");
        for (condition, expected) in [
            ("$a < $b", "$a >= $b"),
            ("$a <= 14", "$a > 14"),
            ("$a > $b", "$a <= $b"),
            ("$a >= $b", "$a < $b"),
        ] {
            check(
                &run("int $a, int $b", &folded(condition)),
                &run("int $a, int $b", &format!("    return {expected};")),
            );
        }
        for types in ["$a, $b", "float $a, float $b", "int $a, ?int $b", "array $a, array $b"] {
            let source = run(types, &folded("$a < $b"));
            check(&source, &source);
        }
        let returned = "    if ($a < $b) {\n        return true;\n    }\n\n    return false;";
        check(&run("$a, $b", returned), &run("$a, $b", "    return $a < $b;"));
    }
}
