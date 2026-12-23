//! Splits `$a = 4 and $b = $a;` into two statements. The `and` operator only
//! runs its right side when the left one is truthy, so the split happens only
//! when the first assigned value is a literal that is truthy by its syntax.

use php_parser::ast::{Arena, IntoNode, Node, StmtExpression, Vec as ArenaVec};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::boolexpr;
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{
    comment_text, indentation, leading_token, rewrite_statements, set_leading_trivia, token_comments,
};
use rustor_base::rule::internal::tokens;

/// Splits two assignments joined by `and` into separate statements.
pub struct AndAssignsToSeparateLines;

impl Rule for AndAssignsToSeparateLines {
    fn name(&self) -> &'static str {
        "and-assigns-to-separate-lines"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        rewrite_statements(root, &mut |statements| {
            if !statements.iter().any(is_splittable) {
                return;
            }
            changed = true;
            let mut result = ArenaVec::with_capacity_in(statements.len() + 1, arena);
            for mut statement in statements.drain(..) {
                if is_splittable(&statement)
                    && let Some((first, second)) = split(arena, &mut statement)
                {
                    result.push(first);
                    result.push(second);
                } else {
                    result.push(statement);
                }
            }
            *statements = result;
        });
        changed
    }
}

fn is_splittable(statement: &Node<'_>) -> bool {
    let Node::StmtExpression(expression) = statement else {
        return false;
    };
    let Some(Node::ExprBinaryLogicalAnd(logical_and)) = &expression.expr else {
        return false;
    };
    let Some(Node::ExprAssign(left)) = &logical_and.left else {
        return false;
    };
    if !matches!(logical_and.right, Some(Node::ExprAssign(_))) || !left.expr.as_ref().is_some_and(is_truthy_literal) {
        return false;
    }
    // a comment inside the expression would end up in a different place
    comment_text(statement) == token_comments(leading_token(statement))
}

/// The two statements a splittable statement becomes.
fn split<'a>(arena: &'a Arena, statement: &mut Node<'a>) -> Option<(Node<'a>, Node<'a>)> {
    let indent = indentation(statement);
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let Some(Node::ExprBinaryLogicalAnd(logical_and)) = expression.expr.take() else {
        return None;
    };
    let left = logical_and.left.take()?;
    let mut right = logical_and.right.take()?;
    set_leading_trivia(arena, &mut right, tokens::whitespace(arena, &format!("\n{indent}")));

    let first = StmtExpression {
        expr: Some(left),
        semi_colon_tkn: Some(tokens::char_token(arena, b';')),
        ..Default::default()
    }
    .node(arena);
    let second = StmtExpression {
        expr: Some(right),
        semi_colon_tkn: expression.semi_colon_tkn,
        ..Default::default()
    }
    .node(arena);
    Some((first, second))
}

/// Whether a value is a literal PHP always reads as true.
fn is_truthy_literal(value: &Node<'_>) -> bool {
    match value {
        Node::ScalarLnumber(literal) => {
            parse_int(&text(literal.value).replace('_', "")).is_some_and(|number| number != 0)
        }
        Node::ScalarDnumber(literal) => text(literal.value)
            .replace('_', "")
            .parse::<f64>()
            .is_ok_and(|number| number != 0.0),
        Node::ScalarString(literal) => is_truthy_string(text(literal.value)),
        Node::ExprConstFetch(_) => boolexpr::is_true(value),
        Node::ExprArray(array) => array.items.as_deref().unwrap_or_default().iter().any(|item| {
            // a spread of an empty array adds nothing
            matches!(item, Node::ExprArrayItem(item) if item.val.is_some() && item.ellipsis_tkn.is_none())
        }),
        _ => false,
    }
}

/// Parses an integer literal as Go's base-prefix aware `ParseInt` does.
fn parse_int(literal: &str) -> Option<i64> {
    let lower = literal.to_ascii_lowercase();
    let (digits, radix) = if let Some(rest) = lower.strip_prefix("0x") {
        (rest, 16)
    } else if let Some(rest) = lower.strip_prefix("0o") {
        (rest, 8)
    } else if let Some(rest) = lower.strip_prefix("0b") {
        (rest, 2)
    } else if lower.len() > 1
        && let Some(rest) = lower.strip_prefix('0')
    {
        (rest, 8)
    } else {
        (lower.as_str(), 10)
    };
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return None;
    }
    i64::from_str_radix(digits, radix).ok()
}

/// Accepts a quoted literal that is neither empty nor "0". A double-quoted
/// escape could spell "0", so only escape-free ones count.
fn is_truthy_string(quoted: &str) -> bool {
    let bytes = quoted.as_bytes();
    if bytes.len() < 2 {
        return false;
    }
    let quote = bytes[0];
    let content = &quoted[1..quoted.len() - 1];
    if quote != b'\'' && quote != b'"' {
        return false;
    }
    if quote == b'"' && content.contains('\\') {
        return false;
    }
    !content.is_empty() && content != "0"
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn splits_two_assignments_joined_by_and() {
        assert_rule(
            &AndAssignsToSeparateLines,
            "<?php\nfunction run() {\n    $token = 4 and $tokens[] = $token;\n}",
            "<?php\nfunction run() {\n    $token = 4;\n    $tokens[] = $token;\n}",
        );
    }

    #[test]
    fn splits_after_a_truthy_string() {
        assert_rule(
            &AndAssignsToSeparateLines,
            "<?php\nfunction run() {\n    $name = 'value' and $names[] = $name;\n}",
            "<?php\nfunction run() {\n    $name = 'value';\n    $names[] = $name;\n}",
        );
    }

    #[test]
    fn splits_after_a_non_empty_array() {
        assert_rule(
            &AndAssignsToSeparateLines,
            "<?php\nfunction run() {\n    $items = [1] and $copy = $items;\n}",
            "<?php\nfunction run() {\n    $items = [1];\n    $copy = $items;\n}",
        );
    }

    #[test]
    fn skips_a_zero_whose_and_never_runs_the_right_side() {
        let source = "<?php\n$token = 0 and $tokens[] = $token;";
        assert_rule(&AndAssignsToSeparateLines, source, source);
    }

    #[test]
    fn skips_the_falsy_string_zero() {
        let source = "<?php\n$token = '0' and $tokens[] = $token;";
        assert_rule(&AndAssignsToSeparateLines, source, source);
    }

    #[test]
    fn skips_an_escape_that_may_spell_zero() {
        let source = "<?php\n$token = \"\\60\" and $tokens[] = $token;";
        assert_rule(&AndAssignsToSeparateLines, source, source);
    }

    #[test]
    fn skips_an_empty_array() {
        let source = "<?php\n$items = [] and $copy = $items;";
        assert_rule(&AndAssignsToSeparateLines, source, source);
    }

    #[test]
    fn skips_a_value_of_unknown_truthiness() {
        let source = "<?php\n$token = $next and $tokens[] = $token;";
        assert_rule(&AndAssignsToSeparateLines, source, source);
    }

    #[test]
    fn skips_a_condition() {
        let source = "<?php\nif ($token = 4 and $tokens[] = $token) {\n}";
        assert_rule(&AndAssignsToSeparateLines, source, source);
    }

    #[test]
    fn skips_a_comment_inside_the_expression() {
        let source = "<?php\n$token = 4 /* first */ and $tokens[] = $token;";
        assert_rule(&AndAssignsToSeparateLines, source, source);
    }
}
