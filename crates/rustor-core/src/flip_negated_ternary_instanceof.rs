//! Turns `! $object instanceof Foo ? a : b` into `$object instanceof Foo ? b : a`,
//! dropping the negation by swapping the branches. A short ternary has no true
//! branch to swap and is left alone.

use php_parser::ast::{Arena, ExprTernary, Node};
use php_parser::visitor::walk_mut::walk_mut;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::{leading_token, set_leading_trivia, token_comments};

/// Flips a ternary whose condition is a negated instanceof.
pub struct FlipNegatedTernaryInstanceof;

impl Rule for FlipNegatedTernaryInstanceof {
    fn name(&self) -> &'static str {
        "flip-negated-ternary-instanceof"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        walk_mut(root, &mut |node| {
            if let Node::ExprTernary(ternary) = node {
                changed |= flip(context.arena, ternary);
            }
        });
        changed
    }
}

fn flip<'a>(arena: &'a Arena, ternary: &mut ExprTernary<'a>) -> bool {
    if ternary.if_true.is_none() {
        return false;
    }
    let Some(Node::ExprBooleanNot(not)) = &ternary.cond else {
        return false;
    };
    if !token_comments(not.exclamation_tkn).is_empty() {
        return false;
    }
    let mut condition = not.expr.as_ref();
    if let Some(Node::ExprBrackets(brackets)) = condition {
        if !token_comments(brackets.open_parenthesis_tkn).is_empty()
            || !token_comments(brackets.close_parenthesis_tkn).is_empty()
        {
            return false;
        }
        condition = brackets.expr.as_ref();
    }
    let Some(condition) = condition else {
        return false;
    };
    if !matches!(condition, Node::ExprInstanceOf(_)) {
        return false;
    }
    match leading_token(condition) {
        Some(leading) if token_comments(Some(leading)).is_empty() => {}
        _ => return false,
    }
    let trivia = not.exclamation_tkn.and_then(|token| token.free_floating);

    let Some(Node::ExprBooleanNot(not)) = ternary.cond.take() else {
        return true;
    };
    let Some(mut condition) = not.expr.take() else {
        return true;
    };
    if let Node::ExprBrackets(brackets) = condition {
        let Some(inner) = brackets.expr.take() else {
            return true;
        };
        condition = inner;
    }
    set_leading_trivia(arena, &mut condition, trivia);
    ternary.cond = Some(condition);

    if let (Some(if_true), Some(if_false)) = (ternary.if_true.as_mut(), ternary.if_false.as_mut())
        && let (Some(true_leading), Some(false_leading)) = (leading_token(if_true), leading_token(if_false))
    {
        set_leading_trivia(arena, if_true, false_leading.free_floating);
        set_leading_trivia(arena, if_false, true_leading.free_floating);
    }
    std::mem::swap(&mut ternary.if_true, &mut ternary.if_false);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn flips_a_negated_instanceof_ternary() {
        assert_rule(
            &FlipNegatedTernaryInstanceof,
            "<?php\nfunction run($object) {\n    return ! $object instanceof Product ? null : $object->getPrice();\n}",
            "<?php\nfunction run($object) {\n    return $object instanceof Product ? $object->getPrice() : null;\n}",
        );
    }

    #[test]
    fn drops_brackets_around_the_instanceof() {
        assert_rule(
            &FlipNegatedTernaryInstanceof,
            "<?php\necho !($object instanceof Product) ? 'no' : 'yes';",
            "<?php\necho $object instanceof Product ? 'yes' : 'no';",
        );
    }

    #[test]
    fn keeps_multi_line_branch_layout() {
        assert_rule(
            &FlipNegatedTernaryInstanceof,
            "<?php\necho !$object instanceof Product\n    ? 'no'\n    : 'yes';",
            "<?php\necho $object instanceof Product\n    ? 'yes'\n    : 'no';",
        );
    }

    #[test]
    fn keeps_a_short_ternary() {
        assert_rule(
            &FlipNegatedTernaryInstanceof,
            "<?php\necho ! $object instanceof Product ?: null;",
            "<?php\necho ! $object instanceof Product ?: null;",
        );
    }

    #[test]
    fn keeps_a_positive_instanceof() {
        assert_rule(
            &FlipNegatedTernaryInstanceof,
            "<?php\necho $object instanceof Product ? $object->getPrice() : null;",
            "<?php\necho $object instanceof Product ? $object->getPrice() : null;",
        );
    }

    #[test]
    fn keeps_another_negated_condition() {
        assert_rule(
            &FlipNegatedTernaryInstanceof,
            "<?php\necho ! $isValid ? 'no' : 'yes';",
            "<?php\necho ! $isValid ? 'no' : 'yes';",
        );
    }
}
