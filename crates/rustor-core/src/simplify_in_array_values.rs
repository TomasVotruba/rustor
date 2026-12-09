//! Drops the `array_values()` wrapped around the haystack of `in_array()`: the
//! search reads only the values, so re-indexing the array first changes nothing.

use php_parser::ast::{Arena, Node};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::{funccall, nodewalk};

/// Replaces `in_array($needle, array_values($haystack))` with `in_array($needle, $haystack)`.
pub struct SimplifyInArrayValues;

impl Rule for SimplifyInArrayValues {
    fn name(&self) -> &'static str {
        "simplify-in-array-values"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            changed |= unwrap_haystack(context.arena, node);
            true
        });
        changed
    }
}

fn unwrap_haystack<'a>(arena: &'a Arena, node: &mut Node<'a>) -> bool {
    if funccall::named(node, "in_array", 2).is_none() && funccall::named(node, "in_array", 3).is_none() {
        return false;
    }
    let Node::ExprFunctionCall(call) = node else {
        return false;
    };
    let Some(Node::Argument(haystack)) = call.args.as_mut().and_then(|args| args.get_mut(1)) else {
        return false;
    };
    let Some(values_call) = haystack.expr.as_ref() else {
        return false;
    };
    if funccall::named(values_call, "array_values", 1).is_none() {
        return false;
    }
    // a comment inside array_values() goes with it
    let leading = nodewalk::leading_token(values_call);
    if nodewalk::comment_text(values_call) != nodewalk::token_comments(leading) {
        return false;
    }
    let trivia = leading.and_then(|token| token.free_floating);

    let Some(Node::ExprFunctionCall(values_call)) = haystack.expr.as_mut() else {
        return false;
    };
    let Some(mut inner) = funccall::take_argument_expressions(values_call).into_iter().next() else {
        return false;
    };
    nodewalk::set_leading_trivia(arena, &mut inner, trivia);
    haystack.expr = Some(inner);
    true
}

#[cfg(test)]
mod tests {
    use super::SimplifyInArrayValues;
    use rustor_base::testing::assert_rule;

    fn assert(source: &str, expected: &str) {
        assert_rule(&SimplifyInArrayValues, source, expected);
    }

    #[test]
    fn drops_array_values_around_the_haystack() {
        assert(
            "<?php\nreturn in_array('key', array_values($array), true);",
            "<?php\nreturn in_array('key', $array, true);",
        );
    }

    #[test]
    fn drops_it_in_a_two_argument_call() {
        assert(
            "<?php\nreturn in_array($needle, \\array_values($this->items));",
            "<?php\nreturn in_array($needle, $this->items);",
        );
    }

    #[test]
    fn keeps_array_values_around_the_needle() {
        assert(
            "<?php\nreturn in_array(array_values($a), $b);",
            "<?php\nreturn in_array(array_values($a), $b);",
        );
    }

    #[test]
    fn keeps_another_function() {
        assert(
            "<?php\nreturn in_array('key', array_keys($array));",
            "<?php\nreturn in_array('key', array_keys($array));",
        );
    }

    #[test]
    fn keeps_a_comment_inside_array_values() {
        assert(
            "<?php\nreturn in_array('key', array_values(/* list */ $array));",
            "<?php\nreturn in_array('key', array_values(/* list */ $array));",
        );
    }
}
