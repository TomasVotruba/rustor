//! Replaces the word operators `and`/`or` with `&&`/`||`. The symbols bind tighter than an assignment, a ternary
//! or `??`, so any operand that would now parse differently is parenthesized to keep its meaning. As in Rector,
//! `$file = fopen() or die()` is left alone. A `print` operand is parenthesized unless it comes last. An operand
//! chain broken over lines is joined onto one line, and parentheses around an operand are kept only where needed.

use php_parser::ast::{Arena, ExprBinaryBooleanAnd, ExprBinaryBooleanOr, IntoNode, Node};
use php_parser::token::{Token, TokenId};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall::is_constant;
use rustor_base::rule::internal::nodewalk::{self, leading_token, set_leading_trivia};
use rustor_base::rule::internal::precedence;
use rustor_base::rule::internal::tokens;

/// Replaces `and` with `&&` and `or` with `||`.
pub struct LogicalToBoolean;

impl Rule for LogicalToBoolean {
    fn name(&self) -> &'static str {
        "logical-to-boolean"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        nodewalk::replace(root, &mut |node| {
            let replaced = replace_logical(arena, node);
            changed |= replaced.is_some();
            replaced
        });
        changed
    }
}

fn replace_logical<'a>(arena: &'a Arena, node: &mut Node<'a>) -> Option<Node<'a>> {
    let left = logical_left(node)?;
    if let Some(Node::ExprAssign(assign)) = left
        && !assign.expr.as_ref().is_some_and(is_boolean)
    {
        return None;
    }
    let mut converted = convert(arena, node)?;
    join_operands(arena, &mut converted);
    Some(converted)
}

/// Puts single spaces around the operators of a boolean chain, in place of the line breaks that split it,
/// keeping any comment.
fn join_operands<'a>(arena: &'a Arena, node: &mut Node<'a>) {
    match node {
        Node::ExprBrackets(chain) => {
            if let Some(expr) = chain.expr.as_mut() {
                join_operands(arena, expr);
            }
        }
        Node::ExprBinaryBooleanAnd(chain) => {
            join_operator(arena, &mut chain.op_tkn, chain.right.as_mut());
            join_children(arena, chain.left.as_mut(), chain.right.as_mut());
        }
        Node::ExprBinaryBooleanOr(chain) => {
            join_operator(arena, &mut chain.op_tkn, chain.right.as_mut());
            join_children(arena, chain.left.as_mut(), chain.right.as_mut());
        }
        _ => {}
    }
}

fn join_children<'a>(arena: &'a Arena, left: Option<&mut Node<'a>>, right: Option<&mut Node<'a>>) {
    if let Some(left) = left {
        join_operands(arena, left);
    }
    if let Some(right) = right {
        join_operands(arena, right);
    }
}

fn join_operator<'a>(arena: &'a Arena, operator: &mut Option<&'a Token<'a>>, right: Option<&mut Node<'a>>) {
    if let Some(token) = operator.as_mut()
        && let Some(collapsed) = collapsed_whitespace(arena, token)
    {
        *token = collapsed;
    }
    if let Some(right) = right
        && let Some(leading) = leading_token(right)
        && let Some(collapsed) = collapsed_whitespace(arena, leading)
    {
        set_leading_trivia(arena, right, collapsed.free_floating);
    }
}

/// The token with a single space ahead in place of trivia made of whitespace alone, or none to leave it.
fn collapsed_whitespace<'a>(arena: &'a Arena, carrier: &Token<'a>) -> Option<&'a Token<'a>> {
    let trivia = carrier.free_floating.filter(|trivia| !trivia.is_empty())?;
    if !tokens::whitespace_only(Some(trivia)) {
        return None;
    }
    Some(tokens::with_trivia(arena, carrier, tokens::whitespace(arena, " ")))
}

/// The left operand of an `and` or `or`, itself possibly missing.
fn logical_left<'t, 'a>(node: &'t Node<'a>) -> Option<Option<&'t Node<'a>>> {
    match node {
        Node::ExprBinaryLogicalAnd(logical) => Some(logical.left.as_ref()),
        Node::ExprBinaryLogicalOr(logical) => Some(logical.left.as_ref()),
        _ => None,
    }
}

/// Turns a logical operator and the logical operators nested in it into their symbol forms, parenthesizing the
/// operands that would otherwise rebind.
fn convert<'a>(arena: &'a Arena, node: &mut Node<'a>) -> Option<Node<'a>> {
    match node {
        Node::ExprBinaryLogicalAnd(logical) => {
            let (left, right) = convert_operands(
                arena,
                logical.left.take()?,
                logical.right.take()?,
                precedence::BOOLEAN_AND,
            );
            Some(
                ExprBinaryBooleanAnd {
                    position: logical.position,
                    left: Some(left),
                    op_tkn: logical
                        .op_tkn
                        .map(|token| respell(arena, token, TokenId::T_BOOLEAN_AND, "&&")),
                    right: Some(right),
                    ..Default::default()
                }
                .node(arena),
            )
        }
        Node::ExprBinaryLogicalOr(logical) => {
            let (left, right) = convert_operands(
                arena,
                logical.left.take()?,
                logical.right.take()?,
                precedence::BOOLEAN_OR,
            );
            Some(
                ExprBinaryBooleanOr {
                    position: logical.position,
                    left: Some(left),
                    op_tkn: logical
                        .op_tkn
                        .map(|token| respell(arena, token, TokenId::T_BOOLEAN_OR, "||")),
                    right: Some(right),
                    ..Default::default()
                }
                .node(arena),
            )
        }
        _ => None,
    }
}

fn convert_operands<'a>(arena: &'a Arena, left: Node<'a>, right: Node<'a>, level: u8) -> (Node<'a>, Node<'a>) {
    let mut left = unwrap(arena, left);
    let mut right = unwrap(arena, right);
    if logical_left(&left).is_some()
        && let Some(converted) = convert(arena, &mut left)
    {
        left = converted;
    }
    if logical_left(&right).is_some()
        && let Some(converted) = convert(arena, &mut right)
    {
        right = converted;
    }
    if !matches!(right, Node::ExprPrint(_)) {
        right = precedence::wrap_loose_right_edge(arena, right, level, false);
    }
    // `@include $file` is bracketed whole, as Rector prints it
    left = if matches!(left, Node::ExprErrorSuppress(_)) && !precedence::binds_tighter(&left, level) {
        precedence::wrap(arena, left)
    } else {
        precedence::wrap_loose_right_edge(arena, left, level, true)
    };
    (left, right)
}

/// Drops the parentheses around an operand, handing the opening one's trivia to the operand; convert_operands
/// puts them back where the operand needs them. Parentheses holding a comment before the closing one stay.
fn unwrap<'a>(arena: &'a Arena, mut operand: Node<'a>) -> Node<'a> {
    let Node::ExprBrackets(brackets) = &mut operand else {
        return operand;
    };
    if brackets
        .close_parenthesis_tkn
        .is_some_and(|close| close.free_floating.is_some_and(|trivia| !trivia.is_empty()))
    {
        return operand;
    }
    let Some(expr) = brackets.expr.as_ref() else {
        return operand;
    };
    match leading_token(expr) {
        Some(leading) if leading.free_floating.is_none_or(|trivia| trivia.is_empty()) => {}
        _ => return operand,
    }
    let trivia = brackets.open_parenthesis_tkn.and_then(|open| open.free_floating);
    let Some(mut expr) = brackets.expr.take() else {
        return operand;
    };
    set_leading_trivia(arena, &mut expr, trivia);
    expr
}

fn respell<'a>(arena: &'a Arena, operator: &Token<'a>, id: TokenId, value: &str) -> &'a Token<'a> {
    let respelled = tokens::with_value(arena, operator, value);
    arena.alloc(Token { id, ..*respelled })
}

/// Whether an expression evaluates to a boolean by its syntax.
fn is_boolean(expr: &Node<'_>) -> bool {
    matches!(
        expr,
        Node::ExprBooleanNot(_)
            | Node::ExprCastBool(_)
            | Node::ExprInstanceOf(_)
            | Node::ExprIsset(_)
            | Node::ExprEmpty(_)
            | Node::ExprBinaryBooleanAnd(_)
            | Node::ExprBinaryBooleanOr(_)
            | Node::ExprBinaryLogicalAnd(_)
            | Node::ExprBinaryLogicalOr(_)
            | Node::ExprBinaryLogicalXor(_)
            | Node::ExprBinaryEqual(_)
            | Node::ExprBinaryNotEqual(_)
            | Node::ExprBinaryIdentical(_)
            | Node::ExprBinaryNotIdentical(_)
            | Node::ExprBinarySmaller(_)
            | Node::ExprBinarySmallerOrEqual(_)
            | Node::ExprBinaryGreater(_)
            | Node::ExprBinaryGreaterOrEqual(_)
    ) || is_constant(expr, "true")
        || is_constant(expr, "false")
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&LogicalToBoolean, source, expected);
    }

    #[test]
    fn replaces_and_with_boolean_and() {
        check("<?php\nif (false and true) {}", "<?php\nif (false && true) {}");
    }

    #[test]
    fn keeps_the_closing_label_of_an_empty_heredoc() {
        check(
            "<?php\n$a = <<<E\nE;\n$b = <<<'EOT'\n  EOT;\n$c = ($a and $b);",
            "<?php\n$a = <<<E\nE;\n$b = <<<'EOT'\n  EOT;\n$c = ($a && $b);",
        );
    }

    #[test]
    fn replaces_or_with_boolean_or() {
        check("<?php\nif ($a OR $b) {}", "<?php\nif ($a || $b) {}");
    }

    #[test]
    fn parenthesizes_a_boolean_assignment_on_the_left() {
        check(
            "<?php\nif ($f = false and true) {}",
            "<?php\nif (($f = false) && true) {}",
        );
    }

    #[test]
    fn parenthesizes_an_assignment_in_the_middle_of_a_chain() {
        check(
            "<?php\ntrue and $x = 42 and false;",
            "<?php\ntrue && ($x = 42) && false;",
        );
    }

    #[test]
    fn parenthesizes_a_silenced_include_whole() {
        check(
            "<?php\n(@include_once 'a.php') or die('no');",
            "<?php\n(@include_once 'a.php') || die('no');",
        );
    }

    #[test]
    fn parenthesizes_an_assignment_under_a_negation() {
        check("<?php\n!$y = 42 and true;", "<?php\n!($y = 42) && true;");
    }

    #[test]
    fn parenthesizes_a_compound_assignment_under_a_multiplication() {
        check("<?php\n2 * $x += 42 and true;", "<?php\n2 * ($x += 42) && true;");
    }

    #[test]
    fn parenthesizes_an_assignment_under_a_cast() {
        check("<?php\n(int) $t = 42 and true;", "<?php\n(int) ($t = 42) && true;");
    }

    #[test]
    fn parenthesizes_a_nested_or_under_and() {
        check("<?php\n$a || $b and $c;", "<?php\n($a || $b) && $c;");
    }

    #[test]
    fn parenthesizes_an_existing_or_on_the_right_of_or() {
        check("<?php\n$a or $b || $c;", "<?php\n$a || ($b || $c);");
    }

    #[test]
    fn parenthesizes_xor_under_or() {
        check("<?php\n$a or $b xor $c;", "<?php\n$a || ($b xor $c);");
    }

    #[test]
    fn joins_a_chain_of_and_onto_one_line() {
        check(
            "<?php\nif (\n    $a and\n    $b and\n    $c\n) {}",
            "<?php\nif (\n    $a && $b && $c\n) {}",
        );
    }

    #[test]
    fn keeps_a_comment_between_the_operands() {
        check(
            "<?php\nif (\n    $a and // first\n    $b\n) {}",
            "<?php\nif (\n    $a && // first\n    $b\n) {}",
        );
    }

    #[test]
    fn keeps_and_under_or_unbracketed() {
        check("<?php\n$a or $b and $c;", "<?php\n$a || $b && $c;");
    }

    #[test]
    fn keeps_existing_parentheses() {
        check(
            "<?php\ntrue and ($x = 42) and false;",
            "<?php\ntrue && ($x = 42) && false;",
        );
    }

    #[test]
    fn drops_parentheses_an_operand_does_not_need() {
        check(
            "<?php\ntrue and ($a == 1);\n($b == 2) and print 'x';",
            "<?php\ntrue && $a == 1;\n$b == 2 && print 'x';",
        );
    }

    #[test]
    fn parenthesizes_print_only_on_the_left() {
        check(
            "<?php\n(print 'foo') and (print 'bar');",
            "<?php\n(print 'foo') && print 'bar';",
        );
    }

    #[test]
    fn keeps_the_assign_or_die_idiom() {
        check(
            "<?php\n$file = fopen($path, 'w') or die('Unable to open file!');",
            "<?php\n$file = fopen($path, 'w') or die('Unable to open file!');",
        );
    }

    #[test]
    fn keeps_xor() {
        check("<?php\n$a xor $b;", "<?php\n$a xor $b;");
    }
}
