//! Collapses `is_array($values) && empty($values)`, in either order, into
//! `$values === []`: an empty array is the only array empty() accepts. Only a
//! plain variable checked by both calls is collapsed.

use php_parser::ast::{Arena, ExprArray, ExprBinaryIdentical, IntoNode, Node};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::{funccall, nodewalk, tokens};

/// Replaces `is_array($values) && empty($values)` with `$values === []`.
#[derive(Default)]
pub struct SimplifyEmptyArrayCheck {
    php_version: Option<Version>,
}

impl SimplifyEmptyArrayCheck {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_version(php_version: Version) -> Self {
        SimplifyEmptyArrayCheck {
            php_version: Some(php_version),
        }
    }
}

impl Rule for SimplifyEmptyArrayCheck {
    fn name(&self) -> &'static str {
        "simplify-empty-array-check"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        // PHP 5.4 introduced the short `[]` array the rewrite compares against
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(5, 4)))
        {
            return false;
        }
        let mut changed = false;
        nodewalk::replace(root, &mut |node| {
            let replacement = simplify(context.arena, node);
            changed |= replacement.is_some();
            replacement
        });
        changed
    }
}

fn simplify<'a>(arena: &'a Arena, node: &mut Node<'a>) -> Option<Node<'a>> {
    let Node::ExprBinaryBooleanAnd(boolean_and) = &*node else {
        return None;
    };
    let (left, right) = (boolean_and.left.as_ref()?, boolean_and.right.as_ref()?);
    let (array_checked, empty_checked, empty_on_right) = match checked_variables(left, right) {
        Some((array_checked, empty_checked)) => (array_checked, empty_checked, true),
        None => {
            let (array_checked, empty_checked) = checked_variables(right, left)?;
            (array_checked, empty_checked, false)
        }
    };
    if nodewalk::token_text(array_checked) != nodewalk::token_text(empty_checked) {
        return None;
    }
    // a comment inside the condition goes with it
    let leading = nodewalk::leading_token(node);
    if nodewalk::comment_text(node) != nodewalk::token_comments(leading) {
        return None;
    }
    let trivia = leading.and_then(|token| token.free_floating);

    let Node::ExprBinaryBooleanAnd(boolean_and) = node else {
        return None;
    };
    let empty_side = if empty_on_right {
        boolean_and.right.as_mut()
    } else {
        boolean_and.left.as_mut()
    };
    let Some(Node::ExprEmpty(empty)) = empty_side else {
        return None;
    };
    let mut variable = empty.expr.take()?;
    nodewalk::set_leading_trivia(arena, &mut variable, trivia);
    let space = || tokens::whitespace(arena, " ");
    Some(
        ExprBinaryIdentical {
            left: Some(variable),
            op_tkn: Some(tokens::with_trivia(
                arena,
                tokens::token(arena, TokenId::T_IS_IDENTICAL, "==="),
                space(),
            )),
            right: Some(
                ExprArray {
                    open_bracket_tkn: Some(tokens::with_trivia(arena, tokens::char_token(arena, b'['), space())),
                    close_bracket_tkn: Some(tokens::char_token(arena, b']')),
                    ..Default::default()
                }
                .node(arena),
            ),
            ..Default::default()
        }
        .node(arena),
    )
}

/// Matches `is_array($variable)` and `empty($variable)`, returning the variable
/// each one checks.
fn checked_variables<'t, 'a>(
    is_array_candidate: &'t Node<'a>,
    empty_candidate: &'t Node<'a>,
) -> Option<(&'t Node<'a>, &'t Node<'a>)> {
    let call = funccall::named(is_array_candidate, "is_array", 1)?;
    let Some(Node::Argument(argument)) = call.args.as_ref().and_then(|args| args.first()) else {
        return None;
    };
    let array_checked = argument.expr.as_ref()?;
    let Node::ExprEmpty(empty) = empty_candidate else {
        return None;
    };
    let empty_checked = empty.expr.as_ref()?;
    if !is_plain_variable(array_checked) || !is_plain_variable(empty_checked) {
        return None;
    }
    Some((array_checked, empty_checked))
}

fn is_plain_variable(expr: &Node<'_>) -> bool {
    matches!(expr, Node::ExprVariable(variable) if matches!(variable.name, Some(Node::Identifier(_))))
}

#[cfg(test)]
mod tests {
    use super::SimplifyEmptyArrayCheck;
    use rustor_base::testing::assert_rule;

    fn assert(source: &str, expected: &str) {
        assert_rule(&SimplifyEmptyArrayCheck::new(), source, expected);
    }

    #[test]
    fn collapses_is_array_before_empty() {
        assert(
            "<?php\nreturn is_array($values) && empty($values);",
            "<?php\nreturn $values === [];",
        );
    }

    #[test]
    fn collapses_empty_before_is_array() {
        assert(
            "<?php\nreturn empty($values) && is_array($values);",
            "<?php\nreturn $values === [];",
        );
    }

    #[test]
    fn collapses_a_root_qualified_is_array() {
        assert(
            "<?php\nif (\\is_array($values) && empty($values)) {}",
            "<?php\nif ($values === []) {}",
        );
    }

    #[test]
    fn keeps_a_negated_empty() {
        assert(
            "<?php\nreturn is_array($values) && !empty($values);",
            "<?php\nreturn is_array($values) && !empty($values);",
        );
    }

    #[test]
    fn keeps_different_variables() {
        assert(
            "<?php\nreturn is_array($x) && empty($random);",
            "<?php\nreturn is_array($x) && empty($random);",
        );
    }

    #[test]
    fn keeps_a_call_inside_empty() {
        assert(
            "<?php\nreturn is_array($values) && empty(array_filter($values));",
            "<?php\nreturn is_array($values) && empty(array_filter($values));",
        );
    }

    #[test]
    fn keeps_a_property_fetch() {
        assert(
            "<?php\nreturn is_array($this->values) && empty($this->values);",
            "<?php\nreturn is_array($this->values) && empty($this->values);",
        );
    }

    #[test]
    fn keeps_a_comment_inside() {
        assert(
            "<?php\nreturn is_array($values) /* list */ && empty($values);",
            "<?php\nreturn is_array($values) /* list */ && empty($values);",
        );
    }
}
