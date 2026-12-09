//! Collapses `$value = $value = expr` into `$value = expr`: the outer assign
//! writes back the value the inner one just stored. A variable-variable, a
//! by-reference assign or a comment between the two assigns is left alone.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk;

/// Removes doubled self assigns.
pub struct RemoveDoubleSelfAssign;

impl Rule for RemoveDoubleSelfAssign {
    fn name(&self) -> &'static str {
        "remove-double-self-assign"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        nodewalk::replace(root, &mut |node| {
            let Node::ExprAssign(outer) = node else {
                return None;
            };
            let Some(Node::ExprAssign(inner)) = outer.expr.as_ref() else {
                return None;
            };
            let outer_name = variable_name(outer.var.as_ref()?)?;
            let inner_name = variable_name(inner.var.as_ref()?)?;
            if outer_name != inner_name {
                return None;
            }
            if !nodewalk::token_comments(outer.equal_tkn).is_empty()
                || inner
                    .var
                    .as_ref()
                    .is_some_and(|var| !nodewalk::comment_text(var).is_empty())
            {
                return None;
            }
            nodewalk::leading_token(outer.expr.as_ref()?)?;
            let trivia = nodewalk::leading_token(node)?.free_floating;
            let Node::ExprAssign(outer) = node else {
                return None;
            };
            let mut inner = outer.expr.take()?;
            nodewalk::set_leading_trivia(arena, &mut inner, trivia);
            changed = true;
            Some(inner)
        });
        changed
    }
}

fn variable_name<'a>(node: &Node<'a>) -> Option<&'a [u8]> {
    let Node::ExprVariable(variable) = node else {
        return None;
    };
    let Some(Node::Identifier(identifier)) = variable.name.as_ref() else {
        return None;
    };
    identifier.value
}

#[cfg(test)]
mod tests {
    use super::RemoveDoubleSelfAssign;
    use rustor_base::testing::assert_rule;

    #[test]
    fn collapses_a_doubled_self_assign() {
        assert_rule(
            &RemoveDoubleSelfAssign,
            "<?php\n$validator = $validator = createValidator();",
            "<?php\n$validator = createValidator();",
        );
    }

    #[test]
    fn keeps_an_assign_to_two_different_variables() {
        let source = "<?php\n$first = $second = 1234;";
        assert_rule(&RemoveDoubleSelfAssign, source, source);
    }

    #[test]
    fn keeps_a_by_reference_inner_assign() {
        let source = "<?php\n$value = $value = &$other;";
        assert_rule(&RemoveDoubleSelfAssign, source, source);
    }

    #[test]
    fn keeps_variable_variables() {
        let source = "<?php\n$$name = $$name = 1;";
        assert_rule(&RemoveDoubleSelfAssign, source, source);
    }
}
