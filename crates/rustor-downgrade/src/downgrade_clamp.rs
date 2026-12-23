//! Rewrites the PHP 8.6 `clamp()` call into the nested `max()`/`min()` pair older versions run.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::{argument, argument_position, global_call, global_call_mut};
use rustor_base::rule::internal::nodewalk::{
    comment_text, inspect, leading_token, replace, set_leading_trivia, token_comments,
};
use rustor_base::rule::internal::{funccall, sideeffect};

/// Replaces `clamp($value, $min, $max)` with `max($min, min($max, $value))`.
pub struct DowngradeClamp;

impl Rule for DowngradeClamp {
    fn name(&self) -> &'static str {
        "downgrade-clamp"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["clamp"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        replace(root, &mut |node| {
            let positions = positions(node)?;
            let (call, _) = global_call_mut(node, &["clamp"])?;
            let arguments = call.args.as_mut()?;
            changed = true;
            let [value, mut low, mut high] = positions.map(|position| match &mut arguments[position] {
                Node::Argument(argument) => argument.expr.take(),
                _ => None,
            });
            for first in [&mut low, &mut high].into_iter().flatten() {
                set_leading_trivia(arena, first, None);
            }
            let min = funccall::new(arena, "min", vec![high?, value?]);
            let mut replacement = funccall::new(arena, "max", vec![low?, min]);
            funccall::adopt_leading_trivia(arena, &mut replacement, node);
            Some(replacement)
        });
        changed
    }
}

/// The argument positions of the value, min and max of a `clamp()` call that can be rewritten.
fn positions(node: &Node<'_>) -> Option<[usize; 3]> {
    let (call, _) = global_call(node, &["clamp"])?;
    let arguments = call.args.as_deref()?;
    if arguments.len() != 3 || comment_text(node) != token_comments(leading_token(node)) {
        return None;
    }
    let value = argument(arguments, "value", 0)?.expr.as_ref()?;
    let low = argument(arguments, "min", 1)?.expr.as_ref()?;
    let high = argument(arguments, "max", 2)?.expr.as_ref()?;
    if !reorderable(&[value, low, high]) {
        return None;
    }
    Some([
        argument_position(arguments, "value", 0)?,
        argument_position(arguments, "min", 1)?,
        argument_position(arguments, "max", 2)?,
    ])
}

/// Whether the arguments can be evaluated in another order: all of them pure, or a single impure one beside
/// literals and constants.
fn reorderable(expressions: &[&Node<'_>]) -> bool {
    let mut impure = 0;
    let mut reads_state = 0;
    for expression in expressions {
        if !sideeffect::pure(Some(expression)) {
            impure += 1;
            continue;
        }
        if !is_constant(expression) {
            reads_state += 1;
        }
    }
    impure == 0 || impure == 1 && reads_state == 0
}

fn is_constant(expression: &Node<'_>) -> bool {
    let mut constant = true;
    inspect(expression, &mut |node| {
        if matches!(
            node,
            Node::ExprVariable(_) | Node::ExprStaticPropertyFetch(_) | Node::ExprFunctionCall(_)
        ) {
            constant = false;
        }
        constant
    });
    constant
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeClamp;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradeClamp, Version::new(8, 5), source, expected);
    }

    #[test]
    fn rewrites_positional_arguments() {
        check(
            "<?php\nclamp($value, $min, $max);",
            "<?php\nmax($min, min($max, $value));",
        );
    }

    #[test]
    fn rewrites_named_arguments() {
        check(
            "<?php\nclamp(max: $max, value: $value, min: $min);",
            "<?php\nmax($min, min($max, $value));",
        );
    }

    #[test]
    fn rewrites_a_root_qualified_call_in_an_assignment() {
        check(
            "<?php\n$result = \\clamp($value, 0, 10);",
            "<?php\n$result = max(0, min(10, $value));",
        );
    }

    #[test]
    fn rewrites_a_single_impure_argument_among_literals() {
        check(
            "<?php\n$result = clamp(compute(), 0, 10);",
            "<?php\n$result = max(0, min(10, compute()));",
        );
    }

    #[test]
    fn skips_a_first_class_callable() {
        check("<?php\nclamp(...);", "<?php\nclamp(...);");
    }

    #[test]
    fn skips_a_call_whose_evaluation_order_matters() {
        check(
            "<?php\nclamp(compute(), $min, $max);",
            "<?php\nclamp(compute(), $min, $max);",
        );
    }

    #[test]
    fn skips_a_spread_argument() {
        check("<?php\nclamp(...$arguments);", "<?php\nclamp(...$arguments);");
    }

    #[test]
    fn skips_another_function() {
        check("<?php\nmax($min, $value);", "<?php\nmax($min, $value);");
    }
}
