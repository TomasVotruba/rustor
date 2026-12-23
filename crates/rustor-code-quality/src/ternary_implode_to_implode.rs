//! Drops an empty-array guard in front of `implode()`:
//! `$values === [] ? '' : implode(',', $values)` is just the call, since
//! imploding an empty array gives `''` anyway.

use php_parser::ast::{Arena, Node};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::{funccall, nodewalk, sideeffect};

/// Replaces `$values === [] ? '' : implode(',', $values)` with the call.
pub struct TernaryImplodeToImplode;

impl Rule for TernaryImplodeToImplode {
    fn name(&self) -> &'static str {
        "ternary-implode-to-implode"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        nodewalk::replace(root, &mut |node| {
            let replacement = unwrap(context.arena, node);
            changed |= replacement.is_some();
            replacement
        });
        changed
    }
}

fn unwrap<'a>(arena: &'a Arena, node: &mut Node<'a>) -> Option<Node<'a>> {
    let Node::ExprTernary(ternary) = &*node else {
        return None;
    };
    if !ternary.if_true.as_ref().is_some_and(is_empty_string) {
        return None;
    }
    let Some(Node::ExprBinaryIdentical(condition)) = ternary.cond.as_ref() else {
        return None;
    };
    let checked = condition.left.as_ref()?;
    if !condition.right.as_ref().is_some_and(is_empty_array) || !sideeffect::free(checked) {
        return None;
    }
    let if_false = ternary.if_false.as_ref()?;
    let call = funccall::named(if_false, "implode", 2).or_else(|| funccall::named(if_false, "join", 2))?;
    let mut arguments = call.args.iter().flatten().filter_map(|argument| match argument {
        Node::Argument(argument) => argument.expr.as_ref(),
        _ => None,
    });
    let (glue, pieces) = (arguments.next()?, arguments.next()?);
    if nodewalk::token_text(pieces) != nodewalk::token_text(checked) || !sideeffect::pure(Some(glue)) {
        return None;
    }
    // a comment anywhere but before the ternary would be lost
    let leading = nodewalk::leading_token(node);
    if nodewalk::comment_text(node) != nodewalk::token_comments(leading) {
        return None;
    }
    let trivia = leading.and_then(|token| token.free_floating);

    let Node::ExprTernary(ternary) = node else {
        return None;
    };
    let mut call = ternary.if_false.take()?;
    nodewalk::set_leading_trivia(arena, &mut call, trivia);
    Some(call)
}

fn is_empty_string(expr: &Node<'_>) -> bool {
    matches!(expr, Node::ScalarString(scalar) if matches!(scalar.value, Some(b"''") | Some(b"\"\"")))
}

fn is_empty_array(expr: &Node<'_>) -> bool {
    matches!(expr, Node::ExprArray(array) if array.items.as_ref().is_none_or(|items| items.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::TernaryImplodeToImplode;
    use rustor_base::testing::assert_rule;

    fn assert(source: &str, expected: &str) {
        assert_rule(&TernaryImplodeToImplode, source, expected);
    }

    #[test]
    fn drops_the_empty_array_guard() {
        assert(
            "<?php\nreturn $values === [] ? '' : implode('...', $values);",
            "<?php\nreturn implode('...', $values);",
        );
    }

    #[test]
    fn drops_it_before_join_and_a_long_array() {
        assert(
            "<?php\n$text = $this->items === array() ? \"\" : join(', ', $this->items);",
            "<?php\n$text = join(', ', $this->items);",
        );
    }

    #[test]
    fn keeps_a_different_variable() {
        assert(
            "<?php\nreturn $values === [] ? '' : implode('...', $values + ['___']);",
            "<?php\nreturn $values === [] ? '' : implode('...', $values + ['___']);",
        );
    }

    #[test]
    fn keeps_a_first_class_callable() {
        assert(
            "<?php\nreturn $values === [] ? '' : implode(...);",
            "<?php\nreturn $values === [] ? '' : implode(...);",
        );
    }

    #[test]
    fn keeps_a_glue_with_a_side_effect() {
        assert(
            "<?php\nreturn $values === [] ? '' : implode($this->glue(), $values);",
            "<?php\nreturn $values === [] ? '' : implode($this->glue(), $values);",
        );
    }

    #[test]
    fn keeps_a_non_empty_fallback() {
        assert(
            "<?php\nreturn $values === [] ? '-' : implode(',', $values);",
            "<?php\nreturn $values === [] ? '-' : implode(',', $values);",
        );
    }

    #[test]
    fn keeps_a_guarded_call() {
        assert(
            "<?php\nreturn $this->values() === [] ? '' : implode(',', $this->values());",
            "<?php\nreturn $this->values() === [] ? '' : implode(',', $this->values());",
        );
    }

    #[test]
    fn keeps_a_comment_inside() {
        assert(
            "<?php\nreturn $values === [] ? '' /* none */ : implode(',', $values);",
            "<?php\nreturn $values === [] ? '' /* none */ : implode(',', $values);",
        );
    }
}
