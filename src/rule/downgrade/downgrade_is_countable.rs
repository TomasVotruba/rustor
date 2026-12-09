//! Replaces `is_countable($x)`, which PHP 7.3 added, with
//! `is_array($x) || $x instanceof \Countable`.

use php_parser::ast::Node;

use crate::rector::{FileContext, Rule};
use crate::rule::internal::downgrade::{replace_expression, replace_with_parent};
use crate::rule::internal::funccall::named;
use crate::rule::internal::sideeffect;
use crate::rule::internal::snippet::print;

/// Downgrades `is_countable()` calls.
#[derive(Default)]
pub struct DowngradeIsCountable;

impl Rule for DowngradeIsCountable {
    fn name(&self) -> &'static str {
        "downgrade-is-countable"
    }

    /// The argument is written twice, so a call whose argument could do
    /// something when evaluated is left alone.
    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        replace_with_parent(root, &mut |node, parent| {
            let call = named(node, "is_countable", 1)?;
            let Some([Node::Argument(argument)]) = call.args.as_deref() else {
                return None;
            };
            let argument = argument.expr.as_ref()?;
            if !sideeffect::free(argument) {
                return None;
            }
            let printed = print(argument);
            let code = format!("is_array({printed}) || {printed} instanceof \\Countable");
            let replacement = replace_expression(context.arena, &code, node, parent);
            changed |= replacement.is_some();
            replacement
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeIsCountable;
    use crate::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradeIsCountable, Version::new(8, 4), source, expected);
    }

    #[test]
    fn replaces_is_countable_on_a_variable() {
        check(
            "<?php $items = []; return is_countable($items);",
            "<?php $items = []; return is_array($items) || $items instanceof \\Countable;",
        );
    }

    #[test]
    fn replaces_is_countable_on_a_property() {
        check(
            "<?php if (is_countable($this->items)) {}",
            "<?php if (is_array($this->items) || $this->items instanceof \\Countable) {}",
        );
    }

    #[test]
    fn parenthesizes_the_check_under_a_tighter_operator() {
        check(
            "<?php $ok = !is_countable($items) && $flag;",
            "<?php $ok = !(is_array($items) || $items instanceof \\Countable) && $flag;",
        );
    }

    #[test]
    fn leaves_a_call_argument_alone_it_would_run_twice() {
        let source = "<?php $ok = is_countable($repository->findAll());";
        check(source, source);
    }

    #[test]
    fn leaves_another_function_alone() {
        let source = "<?php $ok = is_array($items);";
        check(source, source);
    }
}
