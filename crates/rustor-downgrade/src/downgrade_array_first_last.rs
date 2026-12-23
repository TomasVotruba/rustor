//! Rewrites the PHP 8.5 `array_first()` and `array_last()` calls into a subscript by `array_key_first()` or
//! `array_key_last()`, which PHP 7.3 added.

use php_parser::ast::{ExprArrayDimFetch, IntoNode, Node};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::global_call_mut;
use rustor_base::rule::internal::nodewalk::{clone, comment_text, replace, set_leading_trivia};
use rustor_base::rule::internal::{funccall, sideeffect, tokens};

/// Replaces `array_first($array)` with `$array[array_key_first($array)]`.
pub struct DowngradeArrayFirstLast;

impl Rule for DowngradeArrayFirstLast {
    fn name(&self) -> &'static str {
        "downgrade-array-first-last"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["array_first", "array_last"]
    }

    /// Rewrites each call whose argument can be read twice; any other argument, such as a call, would run twice
    /// and is declined.
    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        replace(root, &mut |node| {
            if !rewritable(node) {
                return None;
            }
            let (call, name) = global_call_mut(node, &["array_first", "array_last"])?;
            let Some(Node::Argument(argument)) = call.args.as_mut()?.first_mut() else {
                return None;
            };
            let mut array = argument.expr.take()?;
            set_leading_trivia(arena, &mut array, None);
            let key = funccall::new(
                arena,
                &name.replacen("array_", "array_key_", 1),
                vec![clone(arena, &array)],
            );
            let mut fetch = ExprArrayDimFetch {
                var: Some(array),
                open_bracket_tkn: Some(tokens::char_token(arena, b'[')),
                dim: Some(key),
                close_bracket_tkn: Some(tokens::char_token(arena, b']')),
                ..Default::default()
            }
            .node(arena);
            funccall::adopt_leading_trivia(arena, &mut fetch, node);
            changed = true;
            Some(fetch)
        });
        changed
    }
}

/// Whether the node is an `array_first()` or `array_last()` call of one plain argument that is free to read twice.
fn rewritable(node: &Node<'_>) -> bool {
    let Node::ExprFunctionCall(call) = node else {
        return false;
    };
    let Some([argument_node]) = call.args.as_deref() else {
        return false;
    };
    let Node::Argument(argument) = argument_node else {
        return false;
    };
    argument.name.is_none()
        && argument.variadic_tkn.is_none()
        && argument.expr.as_ref().is_some_and(sideeffect::free)
        && comment_text(argument_node).is_empty()
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeArrayFirstLast;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradeArrayFirstLast, Version::new(8, 5), source, expected);
    }

    #[test]
    fn rewrites_array_first() {
        check(
            "<?php\necho array_first($array);",
            "<?php\necho $array[array_key_first($array)];",
        );
    }

    #[test]
    fn rewrites_array_last_of_a_property() {
        check(
            "<?php\nreturn \\array_last($this->items);",
            "<?php\nreturn $this->items[array_key_last($this->items)];",
        );
    }

    #[test]
    fn skips_a_call_argument_which_would_run_twice() {
        check("<?php\necho array_first(load());", "<?php\necho array_first(load());");
    }

    #[test]
    fn skips_a_first_class_callable() {
        check("<?php\n$first = array_first(...);", "<?php\n$first = array_first(...);");
    }

    #[test]
    fn skips_another_function() {
        check("<?php\nreturn strlen('test');", "<?php\nreturn strlen('test');");
    }
}
