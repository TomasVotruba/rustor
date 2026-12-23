//! Drops a `(string)` cast from an operand of `.`: concatenation converts each
//! operand to a string exactly as the cast does.

use php_parser::ast::{Arena, Node};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token, set_leading_trivia, token_comments};

/// Removes string casts from concatenation operands.
#[derive(Default)]
pub struct RemoveConcatAutocast;

impl RemoveConcatAutocast {
    pub fn new() -> Self {
        RemoveConcatAutocast
    }
}

impl Rule for RemoveConcatAutocast {
    fn name(&self) -> &'static str {
        "remove-concat-autocast"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["string", "binary"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::ExprBinaryConcat(concat) = node {
                changed |= uncast(arena, &mut concat.left);
                changed |= uncast(arena, &mut concat.right);
            }
            true
        });
        changed
    }
}

/// Swaps a string cast for the expression it wraps, carrying the cast's
/// leading trivia. A comment between the cast and its operand keeps the cast.
/// Whether the cast was dropped.
fn uncast<'a>(arena: &'a Arena, slot: &mut Option<Node<'a>>) -> bool {
    let Some(Node::ExprCastString(cast)) = slot else {
        return false;
    };
    let Some(cast_token) = cast.cast_tkn else {
        return false;
    };
    let Some(inner) = cast.expr.as_ref().and_then(leading_token) else {
        return false;
    };
    if !token_comments(Some(inner)).is_empty() {
        return false;
    }
    let Some(mut operand) = cast.expr.take() else {
        return false;
    };
    set_leading_trivia(arena, &mut operand, cast_token.free_floating);
    *slot = Some(operand);
    true
}

#[cfg(test)]
mod tests {
    use super::RemoveConcatAutocast;
    use rustor_base::testing::assert_rule;

    #[test]
    fn drops_string_casts_on_both_sides_of_a_concat() {
        assert_rule(
            &RemoveConcatAutocast::new(),
            "<?php
$value = 'hi ' . (string) $name;
$other = (string) $count . (string) $total;",
            "<?php
$value = 'hi ' . $name;
$other = $count . $total;",
        );
    }

    #[test]
    fn keeps_brackets_of_a_cast_binary_operand() {
        assert_rule(
            &RemoveConcatAutocast::new(),
            "<?php
$value = 'sum ' . (string) ($left + $right);",
            "<?php
$value = 'sum ' . ($left + $right);",
        );
    }

    #[test]
    fn keeps_a_cast_outside_a_concat_or_next_to_a_comment() {
        assert_rule(
            &RemoveConcatAutocast::new(),
            "<?php
$value = (string) $name;
$other = 'a' . (string) /* keep */ $name;",
            "<?php
$value = (string) $name;
$other = 'a' . (string) /* keep */ $name;",
        );
    }
}
