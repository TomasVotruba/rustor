//! Folds `$a < $b ? -1 : ($a > $b ? 1 : 0)` into `$a <=> $b`, the spaceship
//! operator PHP 7.0 added. Both ternaries must compare the same pure operands,
//! since the spaceship evaluates them once.

use php_parser::ast::{Arena, Node};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::{self, comment_text, leading_token, set_leading_trivia, token_comments};
use rustor_base::rule::internal::spaceship;

/// Replaces a nested three-way ternary with `<=>`.
#[derive(Default)]
pub struct TernaryToSpaceship {
    php_version: Option<Version>,
}

impl TernaryToSpaceship {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_version(php_version: Version) -> Self {
        TernaryToSpaceship {
            php_version: Some(php_version),
        }
    }
}

impl Rule for TernaryToSpaceship {
    fn name(&self) -> &'static str {
        "ternary-to-spaceship"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        nodewalk::replace(root, &mut |node| as_spaceship(arena, node, &mut changed));
        changed
    }
}

/// The `<=>` a three-way ternary folds to. The outer test is `<` or `>`, the
/// nested one the opposite over the same operands, and the branches yield -1,
/// 1 and 0. A comment anywhere but before the ternary would be lost, so such a
/// ternary is left alone.
fn as_spaceship<'a>(arena: &'a Arena, node: &mut Node<'a>, changed: &mut bool) -> Option<Node<'a>> {
    let outer_smaller = matches(node)?;
    let leading = leading_token(node)?;
    if comment_text(node) != token_comments(Some(leading)) {
        return None;
    }
    *changed = true;
    let Node::ExprTernary(outer) = node else {
        return None;
    };
    let (left, right) = match spaceship::unwrap_owned(outer.cond.take()?) {
        Node::ExprBinarySmaller(comparison) => (comparison.left.take()?, comparison.right.take()?),
        Node::ExprBinaryGreater(comparison) => (comparison.left.take()?, comparison.right.take()?),
        _ => return None,
    };
    let mut folded = if outer_smaller {
        spaceship::new(arena, left, right)
    } else {
        spaceship::new(arena, right, left)
    };
    set_leading_trivia(arena, &mut folded, leading.free_floating);
    Some(folded)
}

/// Whether the node is a foldable three-way ternary, and if so whether its
/// outer test is `<`.
fn matches(node: &Node<'_>) -> Option<bool> {
    let Node::ExprTernary(outer) = node else {
        return None;
    };
    let Node::ExprTernary(inner) = spaceship::unwrap(outer.if_false.as_ref()?) else {
        return None;
    };
    outer.if_true.as_ref()?;
    inner.if_true.as_ref()?;
    let (outer_left, outer_right, outer_smaller) = spaceship::comparison(outer.cond.as_ref()?)?;
    let (inner_left, inner_right, inner_smaller) = spaceship::comparison(inner.cond.as_ref()?)?;
    if inner_smaller == outer_smaller {
        return None;
    }
    if !spaceship::same(outer_left, inner_left) || !spaceship::same(outer_right, inner_right) {
        return None;
    }
    if !yields(outer.if_true.as_ref(), -1) || !yields(inner.if_true.as_ref(), 1) || !yields(inner.if_false.as_ref(), 0)
    {
        return None;
    }
    Some(outer_smaller)
}

fn yields(expr: Option<&Node<'_>>, expected: i32) -> bool {
    expr.and_then(spaceship::int_value) == Some(expected)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn assert_cases(cases: &[(&str, &str)]) {
        for (source, expected) in cases {
            assert_rule(&TernaryToSpaceship::new(), source, expected);
        }
    }

    #[test]
    fn folds_three_way_ternaries() {
        assert_cases(&[
            // folds a smaller-first ternary
            (
                "<?php return ($a < $b) ? -1 : (($a > $b) ? 1 : 0);",
                "<?php return $a <=> $b;",
            ),
            // folds a greater-first ternary into reversed operands
            (
                "<?php return ($a > $b) ? -1 : (($a < $b) ? 1 : 0);",
                "<?php return $b <=> $a;",
            ),
            // folds an unparenthesised condition
            (
                "<?php $order = $a->x < $b->x ? -1 : ($a->x > $b->x ? 1 : 0);",
                "<?php $order = $a->x <=> $b->x;",
            ),
        ]);
    }

    #[test]
    fn leaves_other_ternaries_untouched() {
        assert_cases(&[
            // differing operands
            (
                "<?php return $a < $b ? -1 : ($a > $c ? 1 : 0);",
                "<?php return $a < $b ? -1 : ($a > $c ? 1 : 0);",
            ),
            // other branch values
            (
                "<?php return $a < $b ? -1 : ($a > $b ? 1 : 2);",
                "<?php return $a < $b ? -1 : ($a > $b ? 1 : 2);",
            ),
            // a call operand, it would run once less
            (
                "<?php return $a->get() < $b ? -1 : ($a->get() > $b ? 1 : 0);",
                "<?php return $a->get() < $b ? -1 : ($a->get() > $b ? 1 : 0);",
            ),
            // a non-comparison nested ternary
            (
                "<?php return $foo == 'foo' ? 'it is foo' : (isset($bar) ? 'bar' : 'baz');",
                "<?php return $foo == 'foo' ? 'it is foo' : (isset($bar) ? 'bar' : 'baz');",
            ),
            // a ternary with a comment
            (
                "<?php return $a < $b ? -1 : /* tie */ ($a > $b ? 1 : 0);",
                "<?php return $a < $b ? -1 : /* tie */ ($a > $b ? 1 : 0);",
            ),
        ]);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php return ($a < $b) ? -1 : (($a > $b) ? 1 : 0);";
        assert_rule(&TernaryToSpaceship::with_version(Version::new(5, 6)), source, source);
    }
}
